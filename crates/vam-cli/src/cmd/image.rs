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
}

pub async fn run(cmd: ImageCmd) -> Result<()> {
    match cmd {
        ImageCmd::Check { dir } => check(&dir),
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
