//! The command line of `vam-memory-broker`, in the library so a test can parse it. The `import`
//! subcommand exists only in a bench build (cargo feature `bench`, MBM-R1): a release binary has
//! no way to load turns into a tenant.

use std::path::PathBuf;

use clap::{Args as ClapArgs, Parser, Subcommand};

use crate::embed::{ConfigError, EmbeddingConfig};

/// The four embedding install flags (MEB-R1, MEB-R3): all or none. `vam node init --embedding-model`
/// writes them into the broker's env file; `serve` and `manifest` read the same four.
#[derive(Debug, Clone, Default, ClapArgs)]
pub struct EmbeddingArgs {
    /// The model record id (the manifest label's value).
    #[arg(long)]
    pub embedding_model_id: Option<String>,
    /// The provider's model name.
    #[arg(long)]
    pub embedding_model: Option<String>,
    /// `openai`, `openrouter`, `vercel` or `mock`.
    #[arg(long)]
    pub embedding_provider: Option<String>,
    /// The vector length, 1 to 4096.
    #[arg(long)]
    pub embedding_dims: Option<u32>,
}

impl EmbeddingArgs {
    /// The checked config: `Ok(None)` with no flag, an error naming the wrong flag otherwise.
    pub fn config(&self) -> Result<Option<EmbeddingConfig>, ConfigError> {
        EmbeddingConfig::from_flags(
            self.embedding_model_id.as_deref(),
            self.embedding_model.as_deref(),
            self.embedding_provider.as_deref(),
            self.embedding_dims,
        )
    }
}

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

    #[command(flatten)]
    pub embedding: EmbeddingArgs,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Print the manifest to register with `PUT /v1/hosted/brokers`. With the four embedding
    /// flags it prints the manifest for that model (MEB-R2).
    Manifest {
        #[command(flatten)]
        embedding: EmbeddingArgs,
    },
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
    /// Bench builds only: embed every pending text of a bench tenant in batches (MEB-R19). Refused
    /// when the tenant holds any live row that is not a bench import, or a broker runs on the
    /// state directory. Prints the requests and input tokens; records no usage.
    #[cfg(feature = "bench")]
    BenchEmbed {
        /// The state directory (a test node's, never a live one).
        #[arg(long)]
        state_dir: PathBuf,
        /// The bench tenant id.
        #[arg(long)]
        tenant: String,
        #[command(flatten)]
        embedding: EmbeddingArgs,
        /// The environment variable that holds the embedding API key (never written anywhere).
        #[arg(long)]
        key_env: String,
        /// The most texts per request.
        #[arg(long, default_value_t = crate::bench::DEFAULT_BATCH)]
        batch: usize,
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

    #[cfg(feature = "bench")]
    #[test]
    fn bench_embed_parses_in_a_bench_build() {
        let a = Args::try_parse_from([
            "vam-memory-broker",
            "bench-embed",
            "--state-dir",
            "/x",
            "--tenant",
            "bench",
            "--embedding-model-id",
            "m",
            "--embedding-model",
            "m",
            "--embedding-provider",
            "mock",
            "--embedding-dims",
            "8",
            "--key-env",
            "K",
        ])
        .unwrap();
        let Some(Command::BenchEmbed {
            batch, embedding, ..
        }) = a.command
        else {
            panic!("bench-embed");
        };
        assert_eq!(batch, 32);
        assert_eq!(embedding.config().unwrap().unwrap().dims, 8);
    }

    #[test]
    fn the_embedding_flags_parse_on_serve_and_on_manifest() {
        let flags = [
            "--embedding-model-id",
            "mock-embed",
            "--embedding-model",
            "mock-embed",
            "--embedding-provider",
            "mock",
            "--embedding-dims",
            "64",
        ];
        let serve = Args::try_parse_from(
            ["vam-memory-broker", "--socket", "/s", "--state-dir", "/d"]
                .into_iter()
                .chain(flags),
        )
        .unwrap();
        assert_eq!(serve.embedding.config().unwrap().unwrap().dims, 64);
        let manifest =
            Args::try_parse_from(["vam-memory-broker", "manifest"].into_iter().chain(flags))
                .unwrap();
        let Some(Command::Manifest { embedding }) = manifest.command else {
            panic!("manifest subcommand");
        };
        assert_eq!(embedding.config().unwrap().unwrap().record_id, "mock-embed");
        // No flag: no config.
        let bare = Args::try_parse_from(["vam-memory-broker", "manifest"]).unwrap();
        let Some(Command::Manifest { embedding }) = bare.command else {
            panic!("manifest subcommand");
        };
        assert!(embedding.config().unwrap().is_none());
    }

    #[test]
    fn the_manifest_and_rebuild_subcommands_stay() {
        let cmd = Args::command();
        assert!(cmd.find_subcommand("manifest").is_some());
        assert!(cmd.find_subcommand("rebuild").is_some());
    }
}
