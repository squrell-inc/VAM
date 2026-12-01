//! `vam image …`: work with VAM image recipes (Vamfile Lite). `check` runs on the files alone
//! and needs no node; the checks are the ones the node and marketplace CI run (`vam-spec`).

use std::path::PathBuf;

use anyhow::{bail, Result};
use clap::Subcommand;

#[derive(Subcommand)]
pub enum ImageCmd {
    /// Check an image directory (image.json, Vamfile, Vamfile.lock, packages.txt, COPY sources).
    Check {
        /// The image directory, such as listings/<listing>/images/<name>.
        dir: PathBuf,
    },
    /// Write Vamfile.lock and packages.txt: the apt closure (signature-checked) and pip/npm hashes.
    Lock {
        /// The image directory.
        dir: PathBuf,
        /// snapshot.debian.org timestamp (YYYYMMDDTHHMMSSZ). Default: the existing lock's, else now.
        #[arg(long)]
        snapshot: Option<String>,
        /// File of apt package names the base image already holds, one per line.
        #[arg(long)]
        installed: Option<PathBuf>,
    },
    /// Upload the directory as a draft: the node builds it in a builder VM and admits it only if
    /// TEST passes and the package list matches. Needs the publish right.
    Build {
        /// The image directory (image.json, Vamfile, Vamfile.lock, packages.txt, files).
        dir: Option<PathBuf>,
        /// Refused: a node builds only from a marketplace listing or an uploaded draft.
        #[arg(long)]
        url: Option<String>,
    },
    /// Release a draft image once `status.images` shows it ready.
    Release {
        /// The image, such as `acme/pdf-tools:1`.
        image: String,
    },
}

pub async fn run(host: Option<String>, token: Option<String>, cmd: ImageCmd) -> Result<()> {
    match cmd {
        ImageCmd::Check { dir } => check(&dir),
        ImageCmd::Build { dir, url } => build(host, token, dir, url).await,
        ImageCmd::Release { image } => release(host, token, &image).await,
        ImageCmd::Lock {
            dir,
            snapshot,
            installed,
        } => {
            super::image_lock::run(
                &dir,
                super::image_lock::Options {
                    snapshot,
                    installed,
                },
            )
            .await
        }
    }
}

fn check(dir: &std::path::Path) -> Result<()> {
    match vam_spec::image_dir::check_dir(dir) {
        Ok(c) => {
            let r = &c.recipe;
            println!(
                "ok: {} {} (FROM {}, {} package{}, {} TEST)",
                c.name,
                c.version,
                r.from,
                r.packages.len(),
                if r.packages.len() == 1 { "" } else { "s" },
                r.tests.len()
            );
            Ok(())
        }
        Err(errors) => {
            for e in &errors {
                eprintln!("{e}");
            }
            bail!(
                "{} problem{} in {}",
                errors.len(),
                if errors.len() == 1 { "" } else { "s" },
                dir.display()
            )
        }
    }
}

async fn build(
    host: Option<String>,
    token: Option<String>,
    dir: Option<PathBuf>,
    url: Option<String>,
) -> Result<()> {
    if url.is_some() {
        bail!(
            "a node does not build a recipe from a URL. It builds from a marketplace listing at its \
             pinned tag, or from a draft you upload with `vam image build <dir>` (needs the publish right)"
        );
    }
    let Some(dir) = dir else {
        bail!("name the image directory: `vam image build <dir>`");
    };
    // The same checks the node runs, so a mistake shows here first.
    check(&dir)?;
    let archive = super::catalog::tar_gz_directory(&dir)?;
    let cfg = crate::config::resolve(host, token).await?;
    let c = crate::client::Client::new(&cfg)?;
    let body = c
        .post_multipart(
            "/v1/images/drafts",
            "file",
            "image.tar.gz",
            "application/gzip",
            archive,
            None,
        )
        .await?;
    crate::client::print_json(&body);
    Ok(())
}

async fn release(host: Option<String>, token: Option<String>, image: &str) -> Result<()> {
    let Some((name, major)) = image.rsplit_once(':') else {
        bail!("name the image as <namespace>/<name>:<major>, such as acme/pdf-tools:1");
    };
    let Some((ns, short)) = name.split_once('/') else {
        bail!("name the image as <namespace>/<name>:<major>, such as acme/pdf-tools:1");
    };
    if major.parse::<u32>().is_err() {
        bail!("the image's major version must be a number: {image}");
    }
    let cfg = crate::config::resolve(host, token).await?;
    let c = crate::client::Client::new(&cfg)?;
    let path = format!(
        "/v1/images/{}/{}/{major}/release",
        crate::client::encode_path_segment(ns),
        crate::client::encode_path_segment(short)
    );
    let body = c.post_raw_json(&path, "{}", &uuid_key()).await?;
    crate::client::print_json(&body);
    Ok(())
}

fn uuid_key() -> String {
    format!(
        "image-release-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    )
}
