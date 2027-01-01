//! `vam node init` (without `--check`): install a node, safe to run twice (workstream
//! `machine-base`, MB-1.9).
//!
//! Every step compares before it writes and prints `ok (unchanged)` when it did nothing, so a
//! second run changes no file. `--root DIR` redirects every host path (state dir, assets,
//! `/etc/vam`, the unit directory) under DIR; the command then never needs real root or the
//! real `/dev`. Nothing here weakens the jailer or TLS: the unit has no `--no-jailer` and no
//! `--insecure-dev`. The first admin key is relayed from the `vamd --init` stdout line to our
//! stdout and goes nowhere else: no file, no log, no error text.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{anyhow, bail, Context, Result};
use sha2::{Digest, Sha256};

use super::node_init::{self, Line};
use crate::output::{self, ExitCode};

const STATE_DIR: &str = "/var/lib/vam";
const ASSETS_DIR: &str = "/var/lib/vam/assets";
/// Where the node holds its extra images (`VAMD_IMAGES_DIR`): one folder per image.
pub(crate) const IMAGES_DIR: &str = "/var/lib/vam/images";
const ENV_FILE: &str = "/etc/vam/vamd.env";
const UNIT_FILE: &str = "/etc/systemd/system/vamd.service";
const DEFAULT_PORT: u16 = 8080;

/// What the caller asked for.
pub struct Options {
    pub root: PathBuf,
    pub vamd: Option<PathBuf>,
    pub no_systemd: bool,
    pub no_start: bool,
    pub base: Option<String>,
    pub base_sha256: Option<String>,
    pub host_name: Option<String>,
    pub checkout: Option<PathBuf>,
    pub kit: Option<PathBuf>,
    /// Curated images to build and hold beside the base (`--image vam/python,vam/node`).
    pub images: Vec<String>,
    /// First-party brokers to install and register (`--broker`).
    pub brokers: Vec<super::node_broker::Broker>,
    /// The model record the memory broker embeds with (`--embedding-model`).
    pub embedding_model: Option<String>,
    /// With no `embedding_model`: reuse the embedding flags the memory broker's argument file
    /// already has (`vam upgrade` passes this); the node is not called.
    pub keep_embedding: bool,
    /// The global `--host` and `--token`, used to register the brokers.
    pub api_host: Option<String>,
    pub api_token: Option<String>,
}

fn under(root: &Path, abs: &str) -> PathBuf {
    root.join(abs.trim_start_matches('/'))
}

fn unchanged(step: &str, detail: &str) {
    println!("ok (unchanged) {step}: {detail}");
}

fn done(step: &str, detail: &str) {
    println!("done {step}: {detail}");
}

fn sha256_bytes(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

fn sha256_path(p: &Path) -> Result<String> {
    let mut f = std::fs::File::open(p).with_context(|| format!("read {}", p.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|x| format!("{x:02x}")).collect())
}

/// Write `body` to `path` with `mode` only when the content or the mode differs. Returns
/// whether anything was written. Written to a sibling temp file and renamed, so a crash never
/// leaves a half file.
pub(crate) fn write_if_changed(path: &Path, body: &[u8], mode: u32) -> Result<bool> {
    let same_body = std::fs::read(path).map(|b| b == body).unwrap_or(false);
    let same_mode = std::fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o7777 == mode)
        .unwrap_or(false);
    if same_body && same_mode {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    }
    if same_body {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
        return Ok(true);
    }
    let tmp = path.with_extension("part");
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(&tmp)
            .with_context(|| format!("write {}", tmp.display()))?;
        f.write_all(body)?;
    }
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
    std::fs::rename(&tmp, path)?;
    Ok(true)
}

/// The env file. Paths are the host's own (what the unit will see), never redirected.
pub(crate) fn env_file_text(tls_sans: Option<&str>) -> String {
    let mut s = String::from(
        "# Written by `vam node init`. Paths and settings only: no secrets belong here.\n",
    );
    s.push_str(&format!(
        "VAMD_FIRECRACKER_BIN={ASSETS_DIR}/firecracker\n\
         VAMD_JAILER_BIN={ASSETS_DIR}/jailer\n\
         VAM_KERNEL_PATH={ASSETS_DIR}/vmlinux\n\
         VAM_ROOTFS_PATH={ASSETS_DIR}/rootfs.ext4\n\
         VAMD_DB_PATH={STATE_DIR}/state.db\n"
    ));
    if let Some(sans) = tls_sans.filter(|s| !s.is_empty()) {
        s.push_str(&format!("VAMD_TLS_SANS={sans}\n"));
    }
    s
}

/// The systemd unit. vamd runs as root because the jailer needs it. The stronger sandbox
/// options (`PrivateDevices`, `PrivateTmp`, `ProtectKernel*`, `RestrictNamespaces`) are absent
/// on purpose: the jailer mounts and enters namespaces, and vamd and the jailer use /tmp sockets.
pub(crate) fn unit_text(vamd: &str) -> String {
    format!(
        "[Unit]\n\
Description=VAM node (vamd)\n\
After=network-online.target\n\
Wants=network-online.target\n\
\n\
[Service]\n\
Type=simple\n\
User=root\n\
EnvironmentFile={ENV_FILE}\n\
ExecStart={vamd}\n\
Restart=on-failure\n\
RestartSec=3\n\
LimitNOFILE=65536\n\
# Deliberately not set: PrivateDevices, PrivateTmp, ProtectKernel*, RestrictNamespaces.\n\
# The jailer needs mounts, namespaces, /dev/kvm and /tmp sockets. Never add the jailer-off\n\
# or plain-HTTP switches here.\n\
ProtectSystem=full\n\
ProtectHome=yes\n\
\n\
[Install]\n\
WantedBy=multi-user.target\n"
    )
}

/// The value of `KEY=` in an env file.
fn env_value(text: &str, key: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix('=').map(str::to_string))
}

fn find_vamd(opt: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = opt {
        return Ok(p.to_path_buf());
    }
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("vamd")))
        .filter(|p| p.is_file())
        .ok_or_else(|| anyhow!("no vamd binary found beside vam; install it or pass --vamd PATH"))
}

/// A checkout holds `scripts/build-rootfs.sh`: the explicit one, the cwd, or above the binary.
fn find_checkout_in(opt: Option<&Path>, cwd: Option<&Path>, exe: Option<&Path>) -> Option<PathBuf> {
    let ok = |p: &Path| p.join("scripts/build-rootfs.sh").is_file();
    if let Some(p) = opt {
        return ok(p).then(|| p.to_path_buf());
    }
    if let Some(cwd) = cwd {
        if ok(cwd) {
            return Some(cwd.to_path_buf());
        }
    }
    exe?.ancestors()
        .skip(1)
        .find(|p| ok(p))
        .map(Path::to_path_buf)
}

/// Where the base image is built from, after `--base` (handled before this).
#[derive(Debug, PartialEq, Eq)]
enum Source {
    Kit(PathBuf),
    Checkout(PathBuf),
    None,
}

/// The kit beside the running `vam`: `share/vam/base/` holding `manifest.json`.
fn implicit_kit(exe: Option<&Path>) -> Option<PathBuf> {
    let dir = exe?.parent()?.join("share/vam/base");
    dir.join("manifest.json").is_file().then_some(dir)
}

/// The order: `--kit`, `--checkout`, the kit beside `vam`, a checkout found from the cwd or the
/// binary. A bundle install (kit found) never looks for a checkout.
fn pick_source(
    kit: Option<&Path>,
    checkout: Option<&Path>,
    cwd: Option<&Path>,
    exe: Option<&Path>,
) -> Source {
    if let Some(k) = kit {
        return Source::Kit(k.to_path_buf());
    }
    if checkout.is_some() {
        return find_checkout_in(checkout, cwd, exe).map_or(Source::None, Source::Checkout);
    }
    if let Some(k) = implicit_kit(exe) {
        return Source::Kit(k);
    }
    find_checkout_in(None, cwd, exe).map_or(Source::None, Source::Checkout)
}

/// A node kit: `share/vam/base/` as the bundle ships it, checked against its `manifest.json`
/// (`{"name", "version", "files": {"<path>": "<sha256>"}}`).
struct Kit {
    dir: PathBuf,
    manifest_sha: String,
    files: usize,
}

impl Kit {
    /// Every listed file must exist with its sha256; anything else fails naming the file.
    fn load(dir: &Path) -> Result<Kit> {
        let mpath = dir.join("manifest.json");
        let bytes = std::fs::read(&mpath).with_context(|| format!("read {}", mpath.display()))?;
        let v: serde_json::Value = serde_json::from_slice(&bytes)
            .with_context(|| format!("{} is not valid JSON", mpath.display()))?;
        let files = v["files"].as_object().ok_or_else(|| {
            anyhow!(
                "{}: `files` must be a map of path to sha256",
                mpath.display()
            )
        })?;
        for (rel, want) in files {
            let rp = Path::new(rel);
            if rp.is_absolute() || rp.components().any(|c| c.as_os_str() == "..") {
                bail!("{}: the path {rel} leaves the kit", mpath.display());
            }
            let want = want
                .as_str()
                .ok_or_else(|| anyhow!("{}: {rel} has no sha256", mpath.display()))?;
            let f = dir.join(rp);
            if !f.is_file() {
                bail!(
                    "kit file {} is listed in the manifest but missing",
                    f.display()
                );
            }
            let got = sha256_path(&f)?;
            if !got.eq_ignore_ascii_case(want) {
                bail!(
                    "kit file {} does not match its manifest (sha256 {got}, listed {want})",
                    f.display()
                );
            }
        }
        let builder = dir.join("build-rootfs.sh");
        if !builder.is_file() {
            bail!("kit file {} is missing", builder.display());
        }
        Ok(Kit {
            dir: dir.to_path_buf(),
            manifest_sha: sha256_bytes(&bytes),
            files: files.len(),
        })
    }

    /// The bundled guest init: `vam-runtime` beside `vam`, else at the bundle top above the kit.
    fn runtime(&self, exe: Option<&Path>) -> Result<PathBuf> {
        let beside = exe.and_then(|e| e.parent()).map(|d| d.join("vam-runtime"));
        let top = self.dir.join("../../../vam-runtime");
        [beside, Some(top)]
            .into_iter()
            .flatten()
            .find(|p| p.is_file())
            .ok_or_else(|| anyhow!("no vam-runtime beside vam or at the top of the bundle"))
    }

    /// The document reader the bundle ships (harness-hardening HH-R13, R14): `vam-doc` and
    /// `vam-doc-render` found like `vam-runtime`, and `pdfium/libpdfium.so` in the kit. A bundle
    /// from before rc.8 has none of them; it must not build an image that reads documents as
    /// binary files.
    fn reader(&self, exe: Option<&Path>) -> Result<Reader> {
        let find = |name: &str| -> Result<PathBuf> {
            self.bundled(exe, name).ok_or_else(|| {
                no_reader(&format!("{name} (beside vam or at the top of the bundle)"))
            })
        };
        let doc = find("vam-doc")?;
        let render = find("vam-doc-render")?;
        let pdfium = self.dir.join("pdfium");
        if !pdfium.join("libpdfium.so").is_file() {
            return Err(no_reader(
                &pdfium.join("libpdfium.so").display().to_string(),
            ));
        }
        Ok(Reader {
            doc,
            render,
            pdfium,
            ask: self.bundled(exe, "vam-ask"),
            app: self.bundled(exe, "vam-app"),
        })
    }

    /// A program of the bundle: beside `vam`, or at the top of the bundle.
    fn bundled(&self, exe: Option<&Path>, name: &str) -> Option<PathBuf> {
        let beside = exe.and_then(|e| e.parent()).map(|d| d.join(name));
        let top = self.dir.join("../../..").join(name);
        [beside, Some(top)]
            .into_iter()
            .flatten()
            .find(|p| p.is_file())
    }

    /// Keys the base to the kit manifest, the runtime and the reader, so the same bundle is
    /// `unchanged` and a new runtime or reader rebuilds it (HH-R16).
    fn stamp(&self, runtime_sha: &str, reader: &ReaderShas) -> String {
        let mut h = Sha256::new();
        h.update(b"kit\n");
        h.update(self.manifest_sha.as_bytes());
        h.update(b"\n");
        h.update(runtime_sha.as_bytes());
        h.update(b"\nreader\n");
        h.update(reader.doc.as_bytes());
        h.update(b"\n");
        h.update(reader.render.as_bytes());
        // Only when there is one, so that the base of a bundle without it stays `unchanged`.
        if let Some(ask) = &reader.ask {
            h.update(b"\nask\n");
            h.update(ask.as_bytes());
        }
        if let Some(app) = &reader.app {
            h.update(b"\napp\n");
            h.update(app.as_bytes());
        }
        format!(
            "kit:{}",
            h.finalize()
                .iter()
                .map(|x| format!("{x:02x}"))
                .collect::<String>()
        )
    }
}

/// The reader files of a kit (see `Kit::reader`), the door to an app's data and the app core.
struct Reader {
    doc: PathBuf,
    render: PathBuf,
    pdfium: PathBuf,
    /// `vam-ask`; a bundle without it still installs (agent-apps UA-R99).
    ask: Option<PathBuf>,
    /// `vam-app`; a bundle without it still installs (full-apps FA-R18).
    app: Option<PathBuf>,
}

/// The sha256 of the reader binaries, part of the kit stamp.
struct ReaderShas {
    doc: String,
    render: String,
    ask: Option<String>,
    app: Option<String>,
}

impl Reader {
    fn shas(&self) -> Result<ReaderShas> {
        Ok(ReaderShas {
            doc: sha256_path(&self.doc)?,
            render: sha256_path(&self.render)?,
            ask: self.ask.as_deref().map(sha256_path).transpose()?,
            app: self.app.as_deref().map(sha256_path).transpose()?,
        })
    }

    /// Says what a machine built from this bundle can't do, also when nothing is built.
    fn say_what_is_missing(&self) {
        if self.ask.is_none() {
            println!(
                "this bundle has no vam-ask: the image works without it, but agents can't ask an \
                 app's data"
            );
        }
        if self.app.is_none() {
            println!(
                "this bundle has no vam-app: the image works without it, but apps made of files \
                 can't run"
            );
        }
    }

    /// Hands the reader to the kit's `build-rootfs.sh` (absolute paths).
    fn pass_to(&self, cmd: &mut Command) {
        let abs = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        cmd.env("VAM_DOC_PATH", abs(&self.doc))
            .env("VAM_DOC_RENDER_PATH", abs(&self.render))
            .env("VAM_PDFIUM_DIR", abs(&self.pdfium));
        match &self.ask {
            Some(ask) => cmd.env("VAM_ASK_PATH", abs(ask)),
            None => cmd.env_remove("VAM_ASK_PATH"),
        };
        match &self.app {
            Some(app) => cmd.env("VAM_APP_PATH", abs(app)),
            None => cmd.env_remove("VAM_APP_PATH"),
        };
    }
}

fn no_reader(missing: &str) -> anyhow::Error {
    anyhow!(
        "this kit has no document reader: {missing} is missing; get a node bundle of 0.1.0-rc.8 or later"
    )
}

/// The `--check` line for the kit, or `None` when no kit is in play.
pub(crate) fn kit_line(explicit: Option<&Path>) -> Option<Line> {
    let exe = std::env::current_exe().ok();
    let dir = explicit
        .map(Path::to_path_buf)
        .or_else(|| implicit_kit(exe.as_deref()))?;
    let fix = "re-extract the node bundle; do not edit the files under share/vam/base";
    Some(match Kit::load(&dir) {
        Err(e) => node_init::problem("kit", node_init::Status::Wrong, format!("{e:#}"), fix),
        Ok(k) => match k
            .runtime(exe.as_deref())
            .and_then(|_| k.reader(exe.as_deref()))
        {
            Err(e) => node_init::problem("kit", node_init::Status::Missing, format!("{e:#}"), fix),
            Ok(_) => node_init::good(
                "kit",
                format!("{} matches its manifest ({} files)", dir.display(), k.files),
            ),
        },
    })
}

/// A hash of what goes into the image: the build script, the base files, the source of every
/// crate and spec file the guest binaries are built from, and the lockfile. Recorded in `rootfs.stamp` after a build here.
fn build_stamp(checkout: &Path) -> String {
    fn walk(p: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                let path = e.path();
                if path.is_dir() {
                    walk(&path, out);
                } else {
                    out.push(path);
                }
            }
        }
    }
    let mut files = vec![
        checkout.join("scripts/build-rootfs.sh"),
        checkout.join("scripts/release/build-guest.sh"),
        checkout.join("Cargo.lock"),
    ];
    walk(&checkout.join("scripts/base"), &mut files);
    // Everything compiled into the guest binaries: the same list as GUEST_CRATES in
    // scripts/e2e/firecracker-assets.sh.
    for dir in [
        "crates/vam-app",
        "crates/vam-ask",
        "crates/vam-doc",
        "crates/vam-page",
        "crates/vam-runtime",
        "crates/vam-security",
        "crates/vam-spec",
        "crates/vam-vsock",
        "spec/jig",
        "spec/page",
    ] {
        walk(&checkout.join(dir), &mut files);
    }
    files.retain(|p| !p.components().any(|c| c.as_os_str() == "target"));
    files.sort();
    let mut h = Sha256::new();
    for f in files {
        if let Ok(b) = std::fs::read(&f) {
            h.update(
                f.strip_prefix(checkout)
                    .unwrap_or(&f)
                    .to_string_lossy()
                    .as_bytes(),
            );
            h.update(&b);
        }
    }
    h.finalize().iter().map(|x| format!("{x:02x}")).collect()
}

async fn download(url: &str) -> Result<Vec<u8>> {
    let resp = crate::transport::client_builder()?
        .build()?
        .get(url)
        .send()
        .await
        .with_context(|| format!("download {url}"))?
        .error_for_status()
        .with_context(|| format!("download {url}"))?;
    Ok(resp.bytes().await?.to_vec())
}

/// Put a verified file in place, only when its sha256 is the pinned one. Returns whether it
/// was written.
fn place(dest: &Path, bytes: &[u8], want_sha: &str, mode: u32) -> Result<bool> {
    let got = sha256_bytes(bytes);
    if got != want_sha {
        bail!(
            "sha256 mismatch for {}: got {got}, pinned {want_sha}; nothing was written",
            dest.display()
        );
    }
    write_if_changed(dest, bytes, mode)
}

async fn step_assets(root: &Path) -> Result<()> {
    let assets = under(root, ASSETS_DIR);
    std::fs::create_dir_all(&assets)?;
    let lines = node_init::run_asset_checks(root);
    let bad = |n: &str| {
        lines
            .iter()
            .any(|l| l.check == n && l.status.needs_attention())
    };
    let mut pins: Vec<(String, String)> = std::fs::read_to_string(assets.join("assets.pins"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            Some((k.trim().to_string(), v.trim().to_string()))
        })
        .collect();
    let mut changed = false;
    if bad("firecracker") || bad("jailer") {
        let ver = node_init::pin_value("FC_VERSION");
        let url = format!(
            "https://github.com/firecracker-microvm/firecracker/releases/download/{ver}/firecracker-{ver}-x86_64.tgz"
        );
        let tgz = download(&url).await?;
        let got = sha256_bytes(&tgz);
        if got != node_init::pin_value("FC_SHA256") {
            bail!("sha256 mismatch for the Firecracker release: got {got}; nothing was written");
        }
        let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(&tgz[..]));
        let (mut fc, mut jl) = (None, None);
        for e in ar.entries()? {
            let mut e = e?;
            let name = e
                .path()?
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let mut b = Vec::new();
            if name == format!("firecracker-{ver}-x86_64") {
                e.read_to_end(&mut b)?;
                fc = Some(b);
            } else if name == format!("jailer-{ver}-x86_64") {
                e.read_to_end(&mut b)?;
                jl = Some(b);
            }
        }
        let (fc, jl) = (
            fc.ok_or_else(|| anyhow!("the release has no firecracker binary"))?,
            jl.ok_or_else(|| anyhow!("the release has no jailer binary"))?,
        );
        for (name, b) in [("firecracker", fc), ("jailer", jl)] {
            write_if_changed(&assets.join(name), &b, 0o755)?;
            pins.retain(|(n, _)| n != name);
            pins.push((name.to_string(), sha256_bytes(&b)));
        }
        changed = true;
    }
    if bad("kernel") {
        let url = node_init::pin_value("KERNEL_URL")
            .replace("${KERNEL_NAME}", &node_init::pin_value("KERNEL_NAME"));
        let k = download(&url).await?;
        let want = node_init::pin_value("KERNEL_SHA256");
        place(&assets.join("vmlinux"), &k, &want, 0o644)?;
        pins.retain(|(n, _)| n != "kernel");
        pins.push(("kernel".into(), want));
        changed = true;
    }
    if changed {
        pins.sort();
        let text: String = pins.iter().map(|(n, v)| format!("{n}={v}\n")).collect();
        write_if_changed(&assets.join("assets.pins"), text.as_bytes(), 0o644)?;
        done(
            "assets",
            "firecracker, jailer and the guest kernel are in place (sha256-verified)",
        );
    } else {
        unchanged(
            "assets",
            "firecracker, jailer and the guest kernel are in place",
        );
    }
    Ok(())
}

async fn step_base(root: &Path, o: &Options) -> Result<()> {
    let assets = under(root, ASSETS_DIR);
    let image = assets.join("rootfs.ext4");
    let manifest = assets.join("rootfs.base.json");
    let stamp_file = assets.join("rootfs.stamp");
    let valid = node_init::base_is_ok(root);
    if let Some(src) = &o.base {
        let want = o
            .base_sha256
            .as_deref()
            .ok_or_else(|| anyhow!("--base needs --base-sha256"))?
            .to_ascii_lowercase();
        if valid && sha256_path(&image).ok().as_deref() == Some(want.as_str()) {
            unchanged("base", "the image is in place and matches --base-sha256");
            return Ok(());
        }
        let fetch = |s: String| async move {
            if s.starts_with("http://") || s.starts_with("https://") {
                download(&s).await
            } else {
                std::fs::read(&s).with_context(|| format!("read {s}"))
            }
        };
        let bytes = fetch(src.clone()).await?;
        if sha256_bytes(&bytes) != want {
            bail!("sha256 mismatch for --base {src}; nothing was written");
        }
        // The manifest travels beside the base: `<src without .ext4>.base.json`.
        let man = fetch(format!("{}.base.json", src.trim_end_matches(".ext4"))).await?;
        write_if_changed(&image, &bytes, 0o644)?;
        write_if_changed(&manifest, &man, 0o644)?;
        done("base", "placed the given base image and its manifest");
        return Ok(());
    }
    let exe = std::env::current_exe().ok();
    let source = pick_source(
        o.kit.as_deref(),
        o.checkout.as_deref(),
        std::env::current_dir().ok().as_deref(),
        exe.as_deref(),
    );
    let have_stamp = std::fs::read_to_string(&stamp_file).ok();
    let built = image.is_file() && manifest.is_file() && valid;
    if let Source::Kit(dir) = &source {
        let kit = Kit::load(dir)?;
        let runtime = kit.runtime(exe.as_deref())?;
        let reader = kit.reader(exe.as_deref())?;
        reader.say_what_is_missing();
        let want = kit.stamp(&sha256_path(&runtime)?, &reader.shas()?);
        let stale = have_stamp.as_deref().is_some_and(|h| h.trim() != want);
        if built && !stale {
            unchanged("base", "the base image matches the kit");
            return Ok(());
        }
        println!("building the base image from the kit (this takes a while) ...");
        let abs = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        let mut cmd = Command::new("bash");
        reader.pass_to(&mut cmd);
        let status = cmd
            .arg(abs(&kit.dir).join("build-rootfs.sh"))
            .arg("--runtime")
            .arg(abs(&runtime))
            .current_dir(&kit.dir)
            .env("VAM_ROOTFS_OUT", abs(&image))
            .status()
            .context("run the kit's build-rootfs.sh (needs docker and e2fsprogs)")?;
        if !status.success() {
            bail!("the kit's build-rootfs.sh failed ({status})");
        }
        write_if_changed(&stamp_file, want.as_bytes(), 0o644)?;
        done("base", "built from the kit");
        return Ok(());
    }
    let checkout = match source {
        Source::Checkout(c) => Some(c),
        _ => None,
    };
    let want_stamp = checkout.as_deref().map(build_stamp);
    let stale = matches!((&want_stamp, &have_stamp), (Some(w), Some(h)) if w.trim() != h.trim());
    if built && !stale {
        unchanged("base", "the base image matches its manifest");
        return Ok(());
    }
    let Some(checkout) = checkout else {
        bail!("the base image is missing and nothing to build it from was found: run from a node bundle, pass --kit DIR, pass --checkout DIR, or pass --base PATH|URL --base-sha256 SHA");
    };
    if root != Path::new("/") {
        bail!("refusing to build the base image from a checkout under --root: pass --kit DIR or --base PATH --base-sha256 SHA");
    }
    println!("building the base image (this takes a while) ...");
    let status = Command::new("bash")
        .arg("scripts/build-rootfs.sh")
        .current_dir(&checkout)
        .env("VAM_ROOTFS_OUT", &image)
        .status()
        .context("run scripts/build-rootfs.sh (needs docker, e2fsprogs and musl-gcc)")?;
    if !status.success() {
        bail!("scripts/build-rootfs.sh failed ({status})");
    }
    if let Some(w) = want_stamp {
        write_if_changed(&stamp_file, w.as_bytes(), 0o644)?;
    }
    done("base", "built the base image from the checkout");
    Ok(())
}

/// Run `vamd --init` against the redirected tree through its normal configuration (never
/// `--root`, which `vamd` refuses outside `--preflight`). Its stdout is relayed line by line;
/// the key line goes to our stdout and nowhere else.
fn step_vamd_init(root: &Path, vamd: &Path, tls_sans: Option<&str>) -> Result<Option<String>> {
    let state = under(root, STATE_DIR);
    let tls_before = state.join("tls/ca.pem").is_file();
    // A node that already has its database and certificate is initialised: `vamd --init` would
    // only touch the database's write-ahead log, and a re-run must change nothing.
    if tls_before && state.join("state.db").is_file() {
        unchanged("tls", &format!("{}/tls/ca.pem exists", state.display()));
        unchanged("admin-key", "the node already has an admin key");
        return Ok(None);
    }
    let mut cmd = Command::new(vamd);
    cmd.arg("--init")
        .env("VAMD_DB_PATH", state.join("state.db"))
        .env_remove("VAMD_BOOTSTRAP_API_KEY")
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    if let Some(s) = tls_sans.filter(|s| !s.is_empty()) {
        cmd.env("VAMD_TLS_SANS", s);
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("run {} --init", vamd.display()))?;
    let out = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("no stdout from vamd --init"))?;
    let mut minted = false;
    let mut minted_key = None;
    let mut existing = false;
    for line in BufReader::new(out).lines() {
        let line = line?;
        if let Some(k) = line.strip_prefix("admin key: ") {
            // Held in memory for the broker registration, never written anywhere.
            minted_key = k.split_whitespace().next().map(str::to_string);
        }
        minted |= line.starts_with("admin key: ");
        existing |= line.contains("already has an admin key");
        println!("{line}");
    }
    let status = child.wait()?;
    if !status.success() {
        bail!("vamd --init failed ({status}); nothing further was changed");
    }
    if tls_before {
        unchanged("tls", &format!("{}/tls/ca.pem exists", state.display()));
    } else {
        done(
            "tls",
            &format!("vamd minted its certificate under {}/tls", state.display()),
        );
    }
    if minted {
        done("admin-key", "created (shown above, once)");
    } else if existing {
        unchanged("admin-key", "the node already has an admin key");
    }
    Ok(minted_key)
}

fn step_state_dir(root: &Path) -> Result<()> {
    let dir = under(root, STATE_DIR);
    if dir.is_dir() {
        unchanged("state-dir", &dir.display().to_string());
        return Ok(());
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    done("state-dir", &format!("created {} (0700)", dir.display()));
    Ok(())
}

/// Checks init cannot fix (the rest it fixes, or can only judge once the assets are in place).
fn blocking(lines: &[Line]) -> Vec<&Line> {
    lines
        .iter()
        .filter(|l| l.status.needs_attention())
        .filter(|l| {
            !matches!(
                l.check.as_str(),
                "firecracker" | "jailer" | "kernel" | "base-image" | "jailer-rules"
            )
        })
        .collect()
}

fn fail_with(lines: &[&Line], what: &str) -> anyhow::Error {
    let mut s = String::new();
    for l in lines {
        s.push_str(&format!(
            "{} {}\n  {}\n  fix: {}\n",
            l.status.word(),
            l.check,
            l.detail,
            l.fix
        ));
    }
    print!("{s}");
    output::fail(
        ExitCode::Failure,
        format!("{what}; nothing further was changed"),
    )
}

pub async fn run_install(o: Options) -> Result<()> {
    let root = o.root.clone();
    let vamd = find_vamd(o.vamd.as_deref())?;

    let mut lines = node_init::run_checks(&root, Some(&vamd));
    lines.extend(super::node_broker::requested_check_lines(&o.brokers));
    let stop = blocking(&lines);
    if !stop.is_empty() {
        return Err(fail_with(&stop, "this host cannot run a node"));
    }
    unchanged("checks", "the host can run a node");

    // MEB-R1: the model record is read and judged before this run writes or registers anything.
    let embedding = match o.embedding_model.as_deref() {
        Some(id) => Some(
            super::node_broker::resolve_embedding(
                &root,
                id,
                &o.brokers,
                o.api_host.as_deref(),
                o.api_token.as_deref(),
            )
            .await?,
        ),
        None if o.keep_embedding => super::node_broker::kept_embedding(&root, &o.brokers),
        None => None,
    };

    step_state_dir(&root)?;
    step_assets(&root).await?;
    step_base(&root, &o).await?;
    step_images(&root, &o)?;

    // Everything the node needs is in place: the jailer rules can now be judged for real.
    let after = node_init::run_checks(&root, Some(&vamd));
    let rest: Vec<&Line> = after
        .iter()
        .filter(|l| l.status.needs_attention())
        .collect();
    if !rest.is_empty() {
        return Err(fail_with(
            &rest,
            "the host still fails a check after install",
        ));
    }

    // Keep an existing TLS name list unless --host-name says otherwise.
    let env_path = under(&root, ENV_FILE);
    let existing = std::fs::read_to_string(&env_path).unwrap_or_default();
    let sans = o
        .host_name
        .clone()
        .or_else(|| env_value(&existing, "VAMD_TLS_SANS"));
    let mut env_text = env_file_text(sans.as_deref());
    // A node that holds extra images keeps saying so on every later init, with or without --image.
    if !o.images.is_empty() || env_value(&existing, "VAMD_IMAGES_DIR").is_some() {
        env_text.push_str(&format!("VAMD_IMAGES_DIR={IMAGES_DIR}\n"));
    }
    if write_if_changed(&env_path, env_text.as_bytes(), 0o600)? {
        done("env-file", &format!("wrote {} (0600)", env_path.display()));
    } else {
        unchanged("env-file", &env_path.display().to_string());
    }

    let mut unit_changed = false;
    if o.no_systemd {
        println!("skipped systemd: --no-systemd");
    } else {
        let unit_path = under(&root, UNIT_FILE);
        let text = unit_text(&vamd.display().to_string());
        unit_changed = write_if_changed(&unit_path, text.as_bytes(), 0o644)?;
        if unit_changed {
            done("unit", &format!("wrote {}", unit_path.display()));
        } else {
            unchanged("unit", &unit_path.display().to_string());
        }
    }

    let minted_key = step_vamd_init(&root, &vamd, sans.as_deref())?;

    let mut vamd_started = false;
    if !o.no_systemd && !o.no_start && root == Path::new("/") {
        let _ = Command::new("systemctl").arg("daemon-reload").status();
        let active = Command::new("systemctl")
            .args(["is-active", "--quiet", "vamd"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if unit_changed || !active {
            Command::new("systemctl")
                .args(["enable", "--now", "vamd"])
                .status()
                .context("systemctl enable --now vamd")?;
            if unit_changed && active {
                let _ = Command::new("systemctl").args(["restart", "vamd"]).status();
            }
            vamd_started = true;
            done("service", "vamd is enabled and started");
        } else {
            unchanged("service", "vamd is enabled and running");
        }
    }

    super::node_broker::run_brokers(super::node_broker::Plan {
        root: &root,
        brokers: &o.brokers,
        no_systemd: o.no_systemd,
        no_start: o.no_start,
        vamd_started,
        minted_key: minted_key.as_deref(),
        api_host: o.api_host.as_deref(),
        api_token: o.api_token.as_deref(),
        embedding: embedding.as_ref(),
    })
    .await?;

    let host = o
        .host_name
        .clone()
        .unwrap_or_else(|| "localhost".to_string());
    let ca = format!("{}/tls/ca.pem", under(&root, STATE_DIR).display());
    println!();
    println!("To sign in, from this machine or another:");
    println!("  vam config set-host https://{host}:{DEFAULT_PORT}");
    println!(
        "  vam config set-ca {ca}   (copy ca.pem first when you sign in from another machine)"
    );
    println!(
        "  vam config set-key --from-env VAM_API_KEY   (the admin key printed by the first run)"
    );
    println!("  vam node status");
    println!("Or open the app at https://{host}:{DEFAULT_PORT}/ and sign in with the key.");
    Ok(())
}

/// A curated image `vam node init --image` can build: the short name `build-rootfs.sh --image`
/// takes, and the pins keys that name its image and revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CuratedImage {
    Python,
    Node,
}

impl CuratedImage {
    pub(crate) fn short(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::Node => "node",
        }
    }
    fn revision_key(self) -> &'static str {
        match self {
            Self::Python => "PYTHON_IMAGE_REVISION",
            Self::Node => "NODE_IMAGE_REVISION",
        }
    }
    pub(crate) fn name(self) -> String {
        format!("vam/{}", self.short())
    }
}

/// `vam/python`, `vam/python:1` and `python` name the same image; anything else is refused.
pub(crate) fn parse_images(names: &[String]) -> Result<Vec<CuratedImage>> {
    let mut out = Vec::new();
    for raw in names {
        let bare = raw.trim().split(':').next().unwrap_or("");
        let bare = bare.strip_prefix("vam/").unwrap_or(bare);
        let image = match bare {
            "python" => CuratedImage::Python,
            "node" => CuratedImage::Node,
            _ => bail!("unknown image `{raw}`: this release builds vam/python and vam/node"),
        };
        if !out.contains(&image) {
            out.push(image);
        }
    }
    Ok(out)
}

/// `KEY=value` from a pins file.
fn pin_in(pins: &Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(pins).ok()?;
    text.lines().find_map(|l| {
        let v = l.strip_prefix(key)?.strip_prefix('=')?;
        Some(v.trim().trim_matches(['"', '\'']).to_string())
    })
}

/// The folder an image lives in: `<images dir>/vam-python@1`.
fn image_dir(root: &Path, image: CuratedImage, revision: &str) -> PathBuf {
    under(root, IMAGES_DIR).join(format!("vam-{}@{revision}", image.short()))
}

/// Build each requested image into its folder under the images directory, from the kit or the
/// checkout the base was built from. A folder whose stamp matches is left alone.
fn step_images(root: &Path, o: &Options) -> Result<()> {
    if o.images.is_empty() {
        return Ok(());
    }
    let images = parse_images(&o.images)?;
    let exe = std::env::current_exe().ok();
    let source = pick_source(
        o.kit.as_deref(),
        o.checkout.as_deref(),
        std::env::current_dir().ok().as_deref(),
        exe.as_deref(),
    );
    let abs = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let (builder_dir, pins, stamp_base, runtime, reader) = match &source {
        Source::Kit(dir) => {
            let kit = Kit::load(dir)?;
            let runtime = kit.runtime(exe.as_deref())?;
            let reader = kit.reader(exe.as_deref())?;
            reader.say_what_is_missing();
            let stamp = kit.stamp(&sha256_path(&runtime)?, &reader.shas()?);
            (kit.dir.clone(), kit.dir.join("pins"), stamp, Some(runtime), Some(reader))
        }
        Source::Checkout(c) => {
            if root != Path::new("/") {
                bail!("refusing to build images from a checkout under --root: pass --kit DIR");
            }
            (c.clone(), c.join("scripts/base/pins"), build_stamp(c), None, None)
        }
        Source::None => bail!(
            "images need a recipe to build from: run from a node bundle, pass --kit DIR or pass --checkout DIR"
        ),
    };
    for image in images {
        let revision = pin_in(&pins, image.revision_key())
            .filter(|r| !r.is_empty())
            .ok_or_else(|| anyhow!("{} has no {}", pins.display(), image.revision_key()))?;
        let dir = image_dir(root, image, &revision);
        let want = format!("{stamp_base}\nimage:{}", image.short());
        let stamp_file = dir.join("rootfs.stamp");
        let built = dir.join("rootfs.ext4").is_file() && dir.join("rootfs.base.json").is_file();
        let have = std::fs::read_to_string(&stamp_file).ok();
        let step = format!("image {}", image.name());
        if built && have.as_deref().is_some_and(|h| h.trim() == want) {
            unchanged(&step, &format!("{} matches its recipe", dir.display()));
            continue;
        }
        std::fs::create_dir_all(&dir)?;
        println!("building {} (this takes a while) ...", image.name());
        let mut cmd = Command::new("bash");
        if let Some(reader) = &reader {
            reader.pass_to(&mut cmd);
            cmd.arg(abs(&builder_dir).join("build-rootfs.sh"));
        } else {
            cmd.arg("scripts/build-rootfs.sh");
        }
        cmd.arg("--image").arg(image.short());
        if let Some(r) = &runtime {
            cmd.arg("--runtime").arg(abs(r));
        }
        let status = cmd
            .current_dir(&builder_dir)
            .env("VAM_ROOTFS_OUT", abs(&dir.join("rootfs.ext4")))
            .status()
            .context("run build-rootfs.sh (needs docker and e2fsprogs)")?;
        if !status.success() {
            bail!(
                "build-rootfs.sh --image {} failed ({status})",
                image.short()
            );
        }
        write_if_changed(&stamp_file, want.as_bytes(), 0o644)?;
        done(&step, &format!("built into {}", dir.display()));
    }
    Ok(())
}

/// `--check` lines for the requested images: each folder holds a rootfs and a manifest whose
/// digest matches it.
pub(crate) fn image_lines(root: &Path, names: &[String]) -> Vec<Line> {
    let images = match parse_images(names) {
        Ok(i) => i,
        Err(e) => {
            return vec![node_init::problem(
                "image",
                node_init::Status::Wrong,
                format!("{e:#}"),
                "name vam/python, vam/node, or both",
            )]
        }
    };
    images
        .into_iter()
        .map(|image| {
            let check = format!("image-{}", image.short());
            let fix = format!("run `vam node init --image {}` to build it", image.name());
            let prefix = format!("vam-{}@", image.short());
            let found = std::fs::read_dir(under(root, IMAGES_DIR))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with(&prefix))
                        && p.join("rootfs.ext4").is_file()
                });
            let Some(dir) = found else {
                return node_init::problem(
                    &check,
                    node_init::Status::Missing,
                    format!(
                        "no {} image under {}",
                        image.name(),
                        under(root, IMAGES_DIR).display()
                    ),
                    fix,
                );
            };
            let manifest = dir.join("rootfs.base.json");
            let digest = std::fs::read_to_string(&manifest)
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|v| v["digest"].as_str().map(str::to_string));
            let Some(digest) = digest else {
                return node_init::problem(
                    &check,
                    node_init::Status::Missing,
                    format!(
                        "{} is missing or has no digest: the node would report no runtimes",
                        manifest.display()
                    ),
                    fix,
                );
            };
            let want = digest
                .trim()
                .strip_prefix("sha256:")
                .unwrap_or(digest.trim())
                .to_ascii_lowercase();
            match sha256_path(&dir.join("rootfs.ext4")) {
                Ok(actual) if actual == want => node_init::good(
                    &check,
                    format!("{} (digest matches its manifest)", dir.display()),
                ),
                Ok(actual) => node_init::problem(
                    &check,
                    node_init::Status::Wrong,
                    format!(
                        "{} has sha256 {actual}, its manifest says {want}",
                        dir.display()
                    ),
                    fix,
                ),
                Err(e) => node_init::problem(
                    &check,
                    node_init::Status::Wrong,
                    format!("{} cannot be read: {e}", dir.display()),
                    fix,
                ),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_never_weakens_the_jailer_or_tls() {
        let u = unit_text("/usr/local/bin/vamd");
        let exec = u.lines().find(|l| l.starts_with("ExecStart=")).unwrap();
        assert_eq!(exec, "ExecStart=/usr/local/bin/vamd");
        assert!(u.contains("User=root") && u.contains("EnvironmentFile=/etc/vam/vamd.env"));
        assert!(u.contains("Restart=on-failure"));
        assert!(!u.contains("--no-jailer") && !u.contains("--insecure-dev"));
        assert!(!u.lines().any(|l| l.starts_with("PrivateTmp")));
        let e = env_file_text(Some("node.example"));
        assert!(!e.contains("BOOTSTRAP") && !e.contains("vam_sk"));
    }

    #[test]
    fn write_if_changed_writes_once_and_sets_the_mode() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("etc/vam/vamd.env");
        assert!(write_if_changed(&p, b"A=1\n", 0o600).unwrap());
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!write_if_changed(&p, b"A=1\n", 0o600).unwrap());
        std::fs::write(&p, "edited").unwrap();
        assert!(write_if_changed(&p, b"A=1\n", 0o600).unwrap());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "A=1\n");
    }

    #[test]
    fn a_wrong_sha256_writes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("vmlinux");
        let err = place(&p, b"kernel", &"0".repeat(64), 0o644).unwrap_err();
        assert!(err.to_string().contains("sha256 mismatch"));
        assert!(!p.exists());
        assert!(place(&p, b"kernel", &sha256_bytes(b"kernel"), 0o644).unwrap());
    }

    #[test]
    fn the_env_file_carries_paths_and_an_optional_tls_name() {
        let e = env_file_text(Some("a.example,10.0.0.1"));
        assert_eq!(
            env_value(&e, "VAMD_TLS_SANS").as_deref(),
            Some("a.example,10.0.0.1")
        );
        assert!(env_value(&env_file_text(None), "VAMD_TLS_SANS").is_none());
        assert!(e.contains("VAMD_DB_PATH=/var/lib/vam/state.db"));
    }

    fn tree(r: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(p: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            for e in std::fs::read_dir(p).unwrap().flatten() {
                let q = e.path();
                if q.is_dir() {
                    walk(&q, out)
                } else {
                    out.push((q.clone(), std::fs::read(&q).unwrap()));
                }
            }
        }
        let mut v = Vec::new();
        walk(r, &mut v);
        v.sort();
        v
    }

    #[test]
    fn a_run_installs_then_changes_nothing_and_a_hand_edit_is_repaired() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("root");
        let fx = |rel: &str, body: &str, mode: u32| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        fx("dev/kvm", "", 0o666);
        fx("sys/fs/cgroup/cgroup.controllers", "", 0o644);
        for f in ["firecracker", "jailer"] {
            fx(&format!("var/lib/vam/assets/{f}"), "x", 0o755);
        }
        fx("var/lib/vam/assets/vmlinux", "k", 0o644);
        fx("var/lib/vam/assets/rootfs.ext4", "img", 0o644);
        fx(
            "var/lib/vam/assets/rootfs.base.json",
            r#"{"digest":"sha256:fixture-not-a-real-pin"}"#,
            0o644,
        );
        // A fake vamd: a key the first time, the "already" line after; never --root.
        let vamd = t.path().join("vamd");
        std::fs::write(
            &vamd,
            "#!/bin/sh\n\
case \"$1\" in\n\
--preflight) echo '{\"checks\":[]}';;\n\
--init) d=$(dirname \"$VAMD_DB_PATH\"); mkdir -p $d/tls\n\
  if [ -f $d/state.db ]; then echo 'this node already has an admin key; none shown'\n\
  else echo x > $d/state.db; echo 'admin key: vam_sk_SECRET123'; echo 'save it now; it is not shown again'; fi\n\
  [ -f $d/tls/ca.pem ] || echo ca > $d/tls/ca.pem;;\n\
esac\n",
        )
        .unwrap();
        std::fs::set_permissions(&vamd, std::fs::Permissions::from_mode(0o755)).unwrap();
        let o = || Options {
            root: root.clone(),
            vamd: Some(vamd.clone()),
            no_systemd: false,
            no_start: true,
            base: None,
            base_sha256: None,
            host_name: Some("node.example".into()),
            checkout: None,
            kit: None,
            images: Vec::new(),
            brokers: vec![],
            embedding_model: None,
            keep_embedding: false,
            api_host: None,
            api_token: None,
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(run_install(o())).unwrap();
        let unit = root.join("etc/systemd/system/vamd.service");
        assert!(unit.is_file());
        assert_eq!(
            std::fs::metadata(root.join("etc/vam/vamd.env"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        for (_, body) in tree(&root) {
            assert!(!String::from_utf8_lossy(&body).contains("SECRET123"));
        }
        let before = tree(&root);
        rt.block_on(run_install(o())).unwrap();
        assert_eq!(before, tree(&root), "a second run changed a file");
        std::fs::write(&unit, "edited").unwrap();
        rt.block_on(run_install(o())).unwrap();
        assert_eq!(
            std::fs::read_to_string(&unit).unwrap(),
            unit_text(&vamd.display().to_string())
        );
        std::fs::remove_file(&unit).unwrap();
        let mut n = o();
        n.no_systemd = true;
        rt.block_on(run_install(n)).unwrap();
        assert!(!unit.exists());
    }

    #[test]
    fn a_host_without_kvm_stops_with_a_fix_and_changes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let vamd = t.path().join("vamd");
        std::fs::write(&vamd, "#!/bin/sh\necho '{\"checks\":[]}'\n").unwrap();
        std::fs::set_permissions(&vamd, std::fs::Permissions::from_mode(0o755)).unwrap();
        let root = t.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let o = Options {
            root: root.clone(),
            vamd: Some(vamd),
            no_systemd: true,
            no_start: true,
            base: None,
            base_sha256: None,
            host_name: None,
            checkout: None,
            kit: None,
            images: Vec::new(),
            brokers: vec![],
            embedding_model: None,
            keep_embedding: false,
            api_host: None,
            api_token: None,
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        assert!(rt.block_on(run_install(o)).is_err());
        assert!(tree(&root).is_empty());
        assert!(!root.join("var").exists());
    }

    fn make_kit(top: &Path, builder: &str) -> PathBuf {
        let kit = top.join("share/vam/base");
        std::fs::create_dir_all(&kit).unwrap();
        std::fs::write(kit.join("build-rootfs.sh"), builder).unwrap();
        let m = format!(
            "{{\"name\":\"vam/base:2\",\"version\":\"t\",\"files\":{{\"build-rootfs.sh\":\"{}\"}}}}",
            sha256_bytes(builder.as_bytes())
        );
        std::fs::write(kit.join("manifest.json"), m).unwrap();
        kit
    }

    #[test]
    fn kit_validation_names_the_bad_file() {
        let t = tempfile::tempdir().unwrap();
        let kit = make_kit(t.path(), "a");
        assert_eq!(Kit::load(&kit).unwrap().files, 1);
        std::fs::write(kit.join("build-rootfs.sh"), "b").unwrap();
        let e = format!("{:#}", Kit::load(&kit).err().unwrap());
        assert!(
            e.contains("build-rootfs.sh") && e.contains("does not match"),
            "{e}"
        );
        std::fs::remove_file(kit.join("build-rootfs.sh")).unwrap();
        assert!(format!("{:#}", Kit::load(&kit).err().unwrap()).contains("missing"));
        for bad in [
            "not json",
            r#"{"files":["build-rootfs.sh"]}"#,
            r#"{"files":{"../x":"00"}}"#,
        ] {
            std::fs::write(kit.join("manifest.json"), bad).unwrap();
            assert!(Kit::load(&kit).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_kit_stamp_follows_the_manifest_and_the_runtime() {
        let t = tempfile::tempdir().unwrap();
        let kit = Kit::load(&make_kit(t.path(), "a")).unwrap();
        let r = shas("d", "r");
        assert_eq!(kit.stamp("r1", &r), kit.stamp("r1", &r));
        assert_ne!(kit.stamp("r1", &r), kit.stamp("r2", &r));
        let t2 = tempfile::tempdir().unwrap();
        let other = Kit::load(&make_kit(t2.path(), "b")).unwrap();
        assert_ne!(kit.stamp("r1", &r), other.stamp("r1", &r));
        assert!(kit.stamp("r1", &r).starts_with("kit:"));
    }

    fn shas(doc: &str, render: &str) -> ReaderShas {
        ReaderShas {
            doc: doc.into(),
            render: render.into(),
            ask: None,
            app: None,
        }
    }

    #[test]
    fn kit_stamp_changes_with_the_reader() {
        let t = tempfile::tempdir().unwrap();
        let kit = Kit::load(&make_kit(t.path(), "a")).unwrap();
        let base = kit.stamp("r1", &shas("d1", "x1"));
        assert_ne!(base, kit.stamp("r1", &shas("d2", "x1")));
        assert_ne!(base, kit.stamp("r1", &shas("d1", "x2")));
        assert_eq!(base, kit.stamp("r1", &shas("d1", "x1")));
        let with_ask = |sha: &str| {
            let ask = Some(sha.to_string());
            kit.stamp(
                "r1",
                &ReaderShas {
                    ask,
                    ..shas("d1", "x1")
                },
            )
        };
        assert_ne!(base, with_ask("a1"));
        assert_ne!(with_ask("a1"), with_ask("a2"));
        // full-apps FA-R18.
        let with_app = |sha: &str| {
            let app = Some(sha.to_string());
            kit.stamp(
                "r1",
                &ReaderShas {
                    app,
                    ..shas("d1", "x1")
                },
            )
        };
        assert_ne!(base, with_app("a1"));
        assert_ne!(with_app("a1"), with_app("a2"));
        assert_ne!(with_app("a1"), with_ask("a1"));
    }

    #[test]
    fn a_changed_pdfium_fails_the_kit() {
        let t = tempfile::tempdir().unwrap();
        let kit = t.path().join("share/vam/base");
        std::fs::create_dir_all(kit.join("pdfium")).unwrap();
        std::fs::write(kit.join("build-rootfs.sh"), "a").unwrap();
        std::fs::write(kit.join("pdfium/libpdfium.so"), "pdfium").unwrap();
        let m = format!(
            "{{\"name\":\"vam/base:2\",\"version\":\"t\",\"files\":{{\"build-rootfs.sh\":\"{}\",\"pdfium/libpdfium.so\":\"{}\"}}}}",
            sha256_bytes(b"a"),
            sha256_bytes(b"pdfium")
        );
        std::fs::write(kit.join("manifest.json"), m).unwrap();
        assert_eq!(Kit::load(&kit).unwrap().files, 2);
        std::fs::write(kit.join("pdfium/libpdfium.so"), "changed").unwrap();
        let e = format!("{:#}", Kit::load(&kit).err().unwrap());
        assert!(
            e.contains("pdfium/libpdfium.so") && e.contains("does not match its manifest"),
            "{e}"
        );
    }

    #[test]
    fn a_kit_without_the_reader_says_so() {
        let t = tempfile::tempdir().unwrap();
        let kit = Kit::load(&make_kit(t.path(), "a")).unwrap();
        let e = format!("{:#}", kit.reader(None).err().unwrap());
        assert!(
            e.contains("this kit has no document reader")
                && e.contains("vam-doc")
                && e.contains("0.1.0-rc.8"),
            "{e}"
        );
        for f in ["vam-doc", "vam-doc-render"] {
            std::fs::write(t.path().join(f), "x").unwrap();
        }
        let e = format!("{:#}", kit.reader(None).err().unwrap());
        assert!(e.contains("libpdfium.so"), "{e}");
        std::fs::create_dir_all(t.path().join("share/vam/base/pdfium")).unwrap();
        std::fs::write(t.path().join("share/vam/base/pdfium/libpdfium.so"), "p").unwrap();
        // agent-apps UA-R99 and full-apps FA-R18: a bundle without `vam-ask` or `vam-app` is fine.
        let handed = |var: &str, exe: Option<&Path>| {
            let mut cmd = Command::new("true");
            kit.reader(exe).unwrap().pass_to(&mut cmd);
            cmd.get_envs()
                .find(|(name, _)| *name == var)
                .and_then(|(_, path)| Some(std::fs::read_to_string(path?).unwrap()))
        };
        std::fs::create_dir(t.path().join("bin")).unwrap();
        let vam = t.path().join("bin/vam");
        for (var, name) in [("VAM_ASK_PATH", "vam-ask"), ("VAM_APP_PATH", "vam-app")] {
            assert_eq!(handed(var, None), None);
            std::fs::write(t.path().join(name), "top").unwrap();
            assert_eq!(handed(var, None).as_deref(), Some("top"));
            std::fs::write(t.path().join("bin").join(name), "beside vam").unwrap();
            assert_eq!(handed(var, Some(&vam)).as_deref(), Some("beside vam"));
        }
    }

    #[test]
    fn the_source_order_is_kit_checkout_implicit_kit_implicit_checkout() {
        let t = tempfile::tempdir().unwrap();
        let bundle = t.path().join("bundle");
        let kit = make_kit(&bundle, "a");
        let exe = bundle.join("vam");
        let repo = t.path().join("repo");
        std::fs::create_dir_all(repo.join("scripts")).unwrap();
        std::fs::write(repo.join("scripts/build-rootfs.sh"), "x").unwrap();
        let other = t.path().join("other");
        let pick = |k: Option<&Path>, c: Option<&Path>, cwd: Option<&Path>| {
            pick_source(k, c, cwd, Some(&exe))
        };
        let explicit_kit = t.path().join("k");
        assert_eq!(
            pick(Some(&explicit_kit), Some(&repo), Some(&repo)),
            Source::Kit(explicit_kit.clone())
        );
        assert_eq!(
            pick(None, Some(&repo), Some(&other)),
            Source::Checkout(repo.clone())
        );
        assert_eq!(pick(None, Some(&other), None), Source::None);
        // the kit beside vam beats a checkout in the cwd; a bundle never looks for one
        assert_eq!(pick(None, None, Some(&repo)), Source::Kit(kit));
        let loose = t.path().join("loose/vam");
        assert_eq!(
            pick_source(None, None, Some(&repo), Some(&loose)),
            Source::Checkout(repo)
        );
        assert_eq!(pick_source(None, None, None, Some(&loose)), Source::None);
    }

    #[test]
    fn a_newer_bundle_repoints_the_unit_and_only_the_unit() {
        let old = unit_text("/opt/vam-1/vamd");
        let new = unit_text("/opt/vam-2/vamd");
        assert_ne!(old, new);
        assert!(new.contains("ExecStart=/opt/vam-2/vamd\n"));
        assert_eq!(old.replace("vam-1", "vam-2"), new);
    }

    #[test]
    fn image_names_parse_in_every_spelling_and_unknown_ones_are_refused() {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let got = parse_images(&names(&["vam/python:1", "node", "vam/node"])).unwrap();
        assert_eq!(got, [CuratedImage::Python, CuratedImage::Node]);
        let e = parse_images(&names(&["vam/java"])).unwrap_err().to_string();
        assert!(e.contains("vam/java") && e.contains("vam/python"));
    }

    #[test]
    fn a_requested_image_is_checked_for_its_folder_and_its_digest() {
        let t = tempfile::tempdir().unwrap();
        let names = vec!["vam/node".to_string()];
        let lines = image_lines(t.path(), &names);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].status, node_init::Status::Missing);
        assert!(lines[0].fix.contains("--image vam/node"));

        let dir = image_dir(t.path(), CuratedImage::Node, "1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("rootfs.ext4"), b"image").unwrap();
        let sha = sha256_bytes(b"image");
        std::fs::write(
            dir.join("rootfs.base.json"),
            format!("{{\"name\":\"vam/node:1\",\"digest\":\"sha256:{sha}\"}}"),
        )
        .unwrap();
        assert_eq!(
            image_lines(t.path(), &names)[0].status,
            node_init::Status::Ok
        );

        std::fs::write(dir.join("rootfs.ext4"), b"changed").unwrap();
        assert_eq!(
            image_lines(t.path(), &names)[0].status,
            node_init::Status::Wrong
        );
    }
}
