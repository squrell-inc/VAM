//! The command line of `vam-memory-broker`, in the library so a test can parse it. The `import`
//! subcommand exists only in a bench build (cargo feature `bench`, MBM-R1): a release binary has
//! no way to load turns into a tenant.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "vam-memory-broker",
    version = vam_spec::build_info!().leaked_version_line(),
    about = "HSP memory broker: remember and recall.",
    args_conflicts_with_subcommands = true
)]
pub struct Args {
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Unix domain socket vamd dials.
    #[arg(long)]
    pub socket: Option<PathBuf>,

    /// Directory for the broker's databases and lock (0700).
    #[arg(long)]
    pub state_dir: Option<PathBuf>,

    /// The node's rules file (absent means the compiled defaults; a bad file stops the broker).
    #[arg(long)]
    pub rules: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Print the manifest to register with `PUT /v1/hosted/brokers`.
    Manifest,
    /// Drop and replay each tenant's derived tables from the event log (refused while the broker
    /// runs).
    Rebuild {
        /// The broker's state directory.
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Bench builds only: load a benchmark's turns (JSON lines `{user, agent, text, said_at}`)
    /// into an empty bench tenant. Refused when the tenant already holds memory or a broker
    /// runs on the state directory.
    #[cfg(feature = "bench")]
    Import {
        /// The state directory (a test node's, never a live one).
        #[arg(long)]
        state_dir: PathBuf,
        /// The bench tenant id.
        #[arg(long)]
        tenant: String,
        /// The turns file.
        #[arg(long)]
        file: PathBuf,
        /// A rules file; its `max_facts.personal` is the per-scope cap (absent: the defaults).
        #[arg(long)]
        rules: Option<PathBuf>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[cfg(not(feature = "bench"))]
    #[test]
    fn import_is_absent_without_the_bench_feature() {
        assert!(Args::command().find_subcommand("import").is_none());
        let err = Args::try_parse_from([
            "vam-memory-broker",
            "import",
            "--state-dir",
            "/x",
            "--tenant",
            "bench",
            "--file",
            "/y",
        ])
        .unwrap_err();
        assert!(
            matches!(
                err.kind(),
                clap::error::ErrorKind::InvalidSubcommand | clap::error::ErrorKind::UnknownArgument
            ),
            "{err}"
        );
    }

    #[cfg(feature = "bench")]
    #[test]
    fn import_parses_in_a_bench_build() {
        let a = Args::try_parse_from([
            "vam-memory-broker",
            "import",
            "--state-dir",
            "/x",
            "--tenant",
            "bench",
            "--file",
            "/y",
        ])
        .unwrap();
        assert!(matches!(a.command, Some(Command::Import { .. })));
    }

    #[test]
    fn the_manifest_and_rebuild_subcommands_stay() {
        let cmd = Args::command();
        assert!(cmd.find_subcommand("manifest").is_some());
        assert!(cmd.find_subcommand("rebuild").is_some());
    }
}
