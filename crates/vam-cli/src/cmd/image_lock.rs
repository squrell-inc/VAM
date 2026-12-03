//! `vam image lock <dir>`: writes `Vamfile.lock` and `packages.txt` for an image directory.
//!
//! apt: reads Debian main for the lock's suite from one `snapshot.debian.org` timestamp, checks
//! the signed `InRelease` against the Debian archive keys shipped with VAM (`gpgv` does the
//! check), checks the `Packages` index against the hash `InRelease` gives, and takes the
//! closure of the recipe's packages. pip and npm are not resolved: the recipe must already pin
//! every package exactly (the grammar enforces it), and the lock adds the file hashes the
//! registries publish. Nothing here is trusted beyond those signatures and hashes.

use std::io::Read as _;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use sha2::{Digest, Sha256};
use vam_spec::apt_index;
use vam_spec::image_lock::{AptLock, ImageLock, NpmLock, PipLock, SCHEMA};
use vam_spec::vamfile_lite::{self, Manager};

const SUITE: &str = "trixie";
const SNAPSHOT_HOST: &str = "https://snapshot.debian.org";
const ARCH: &str = "amd64";
const KEYS: [(&str, &[u8]); 2] = [
    (
        "debian-archive-trixie-automatic.pgp",
        include_bytes!("../../assets/debian/debian-archive-trixie-automatic.pgp"),
    ),
    (
        "debian-archive-trixie-stable.pgp",
        include_bytes!("../../assets/debian/debian-archive-trixie-stable.pgp"),
    ),
];

pub struct Options {
    /// `YYYYMMDDTHHMMSSZ`. Default: the snapshot of an existing lock, else now.
    pub snapshot: Option<String>,
    /// File of package names the base image already holds, one per line.
    pub installed: Option<std::path::PathBuf>,
}

pub async fn run(dir: &Path, opts: Options) -> Result<()> {
    let vamfile = std::fs::read_to_string(dir.join("Vamfile"))
        .with_context(|| format!("reading {}/Vamfile", dir.display()))?;
    let recipe = vamfile_lite::parse(&vamfile).map_err(|errs| {
        anyhow!(
            "{}",
            errs.iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        )
    })?;
    let previous = std::fs::read_to_string(dir.join("Vamfile.lock"))
        .ok()
        .and_then(|t| ImageLock::parse(&t).ok());
    let http = reqwest::Client::builder()
        .user_agent("vam-image-lock")
        .timeout(std::time::Duration::from_secs(300))
        .build()?;

    let apt_roots: Vec<String> = recipe
        .packages
        .iter()
        .filter(|p| p.manager == Manager::Apt)
        .map(|p| p.name.clone())
        .collect();
    let apt = if apt_roots.is_empty() {
        None
    } else {
        let snapshot = opts
            .snapshot
            .or_else(|| {
                previous
                    .as_ref()
                    .and_then(|l| l.apt.as_ref().map(|a| a.snapshot.clone()))
            })
            .unwrap_or_else(now_snapshot);
        let installed = match &opts.installed {
            Some(p) => std::fs::read_to_string(p)
                .with_context(|| format!("reading {}", p.display()))?
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect(),
            None => Default::default(),
        };
        Some(lock_apt(&http, &snapshot, &apt_roots, &installed).await?)
    };

    let mut pip = Vec::new();
    let mut npm = Vec::new();
    for p in &recipe.packages {
        let version = p.version.as_deref().unwrap_or_default();
        match p.manager {
            Manager::Apt => {}
            Manager::Pip => pip.push(lock_pip(&http, &p.name, version).await?),
            Manager::Npm => npm.push(lock_npm(&http, &p.name, version).await?),
        }
    }
    pip.sort_by(|a, b| a.name.cmp(&b.name));
    npm.sort_by(|a, b| a.name.cmp(&b.name));

    let lock = ImageLock {
        schema: SCHEMA.into(),
        recipe_hash: vam_spec::image_lock::recipe_hash(&recipe),
        apt,
        pip,
        npm,
    };
    std::fs::write(dir.join("Vamfile.lock"), lock.to_text())?;
    std::fs::write(dir.join("packages.txt"), lock.packages_txt())?;
    println!(
        "locked {} package{} into {}/Vamfile.lock and packages.txt",
        lock.packages_txt().lines().count(),
        if lock.packages_txt().lines().count() == 1 {
            ""
        } else {
            "s"
        },
        dir.display()
    );
    Ok(())
}

async fn lock_apt(
    http: &reqwest::Client,
    snapshot: &str,
    roots: &[String],
    installed: &std::collections::BTreeSet<String>,
) -> Result<AptLock> {
    let base = format!("{SNAPSHOT_HOST}/archive/debian/{snapshot}/dists/{SUITE}");
    let in_release = get(http, &format!("{base}/InRelease")).await?;
    let verified = verify_in_release(&in_release)?;
    let want = format!("main/binary-{ARCH}/Packages.gz");
    let (sha, size) =
        release_hash(&verified, &want).ok_or_else(|| anyhow!("InRelease does not list {want}"))?;
    let gz = get(http, &format!("{base}/{want}")).await?;
    if gz.len() as u64 != size || hex_sha256(&gz) != sha {
        bail!("{want} does not match the hash in the signed InRelease");
    }
    let mut text = String::new();
    flate2::read::GzDecoder::new(&gz[..])
        .read_to_string(&mut text)
        .context("decompressing the Packages index")?;
    let index = apt_index::parse_packages(&text)?;
    let packages = apt_index::closure(&index, roots, installed)?;
    Ok(AptLock {
        suite: SUITE.into(),
        snapshot: snapshot.into(),
        in_release_sha256: hex_sha256(&in_release),
        packages,
    })
}

/// Checks the clearsigned `InRelease` with `gpgv` against the shipped keys and returns the signed
/// text. gpgv is the only part that decides the signature is good.
fn verify_in_release(in_release: &[u8]) -> Result<String> {
    let dir = tempfile::tempdir()?;
    let mut cmd = Command::new("gpgv");
    cmd.arg("--status-fd=1")
        .arg("--output")
        .arg(dir.path().join("signed"));
    for (name, bytes) in KEYS {
        let p = dir.path().join(name);
        std::fs::write(&p, bytes)?;
        cmd.arg("--keyring").arg(&p);
    }
    let file = dir.path().join("InRelease");
    std::fs::write(&file, in_release)?;
    let out = cmd
        .arg(&file)
        .output()
        .context("running gpgv (install gnupg's gpgv to lock apt packages)")?;
    let status = String::from_utf8_lossy(&out.stdout);
    // The archive signs with several keys and ships only some of them to gpgv, so a clean exit
    // is not required: one good, valid signature from a shipped key is, and no bad one.
    let bad = ["BADSIG", "EXPSIG", "EXPKEYSIG", "REVKEYSIG"];
    if bad.iter().any(|b| status.contains(b))
        || !status.contains("GOODSIG")
        || !status.contains("VALIDSIG")
    {
        bail!("InRelease signature is not valid against the Debian archive keys");
    }
    Ok(std::fs::read_to_string(dir.path().join("signed"))?)
}

/// SHA-256 and size of `path` in the `SHA256:` block of a Release file.
fn release_hash(release: &str, path: &str) -> Option<(String, u64)> {
    let mut in_sha256 = false;
    for line in release.lines() {
        if !line.starts_with(' ') {
            in_sha256 = line.starts_with("SHA256:");
            continue;
        }
        if in_sha256 {
            let mut f = line.split_whitespace();
            let (hash, size, name) = (f.next()?, f.next()?, f.next()?);
            if name == path {
                return Some((hash.to_string(), size.parse().ok()?));
            }
        }
    }
    None
}

async fn lock_pip(http: &reqwest::Client, name: &str, version: &str) -> Result<PipLock> {
    let url = format!("https://pypi.org/pypi/{name}/{version}/json");
    let body = get(http, &url)
        .await
        .with_context(|| format!("pip {name}=={version} is not on PyPI"))?;
    let json: serde_json::Value = serde_json::from_slice(&body)?;
    let mut hashes: Vec<String> = json["urls"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["digests"]["sha256"].as_str())
        .map(|h| format!("sha256:{h}"))
        .collect();
    hashes.sort();
    hashes.dedup();
    if hashes.is_empty() {
        bail!("PyPI lists no files for {name}=={version}");
    }
    Ok(PipLock {
        name: name.into(),
        version: version.into(),
        hashes,
    })
}

async fn lock_npm(http: &reqwest::Client, name: &str, version: &str) -> Result<NpmLock> {
    let url = format!("https://registry.npmjs.org/{name}/{version}");
    let body = get(http, &url)
        .await
        .with_context(|| format!("npm {name}@{version} is not on the registry"))?;
    let json: serde_json::Value = serde_json::from_slice(&body)?;
    let integrity = json["dist"]["integrity"]
        .as_str()
        .filter(|i| i.starts_with("sha512-"))
        .ok_or_else(|| anyhow!("the registry gives no sha512 integrity for {name}@{version}"))?;
    Ok(NpmLock {
        name: name.into(),
        version: version.into(),
        integrity: integrity.into(),
    })
}

async fn get(http: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    let resp = http.get(url).send().await?.error_for_status()?;
    Ok(resp.bytes().await?.to_vec())
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Now as `YYYYMMDDTHHMMSSZ` (UTC), the form snapshot.debian.org takes.
fn now_snapshot() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default() as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_hash_is_read_from_the_sha256_block_only() {
        let rel = "MD5Sum:\n aaaa 10 main/binary-amd64/Packages.gz\nSHA256:\n bbbb 20 main/binary-amd64/Packages.gz\n cccc 30 main/binary-amd64/Packages.xz\nDate: x\n";
        assert_eq!(
            release_hash(rel, "main/binary-amd64/Packages.gz"),
            Some(("bbbb".into(), 20))
        );
        assert_eq!(release_hash(rel, "main/source/Sources.gz"), None);
    }

    #[test]
    fn the_timestamp_has_the_snapshot_shape() {
        let s = now_snapshot();
        assert_eq!(s.len(), 16, "{s}");
        assert!(s.as_bytes()[8] == b'T' && s.ends_with('Z'), "{s}");
    }

    #[test]
    fn an_unsigned_in_release_is_refused() {
        assert!(verify_in_release(b"Suite: stable\n").is_err());
    }
}
