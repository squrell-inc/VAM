//! `vam-memory-broker`: the standalone HSP memory broker process.

use std::path::PathBuf;

use clap::{CommandFactory, Parser, Subcommand};
use vam_memory::manifest::MANIFEST_JSON;
use vam_memory::serve::{bind_unix_listener, serve_unix};
use vam_memory::state::StateLock;
use vam_memory::MemoryBroker;

#[derive(Debug, Parser)]
#[command(
    name = "vam-memory-broker",
    version = vam_spec::build_info!().leaked_version_line(),
    about = "HSP memory broker: remember and recall.",
    args_conflicts_with_subcommands = true
)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,

    /// Unix domain socket vamd dials.
    #[arg(long)]
    socket: Option<PathBuf>,

    /// Directory for the broker's databases and lock (0700).
    #[arg(long)]
    state_dir: Option<PathBuf>,

    /// The node's rules file (unread in this build).
    #[arg(long)]
    rules: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print the manifest to register with `PUT /v1/hosted/brokers`.
    Manifest,
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("vam-memory-broker: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let args = Args::parse();
    if let Some(Command::Manifest) = args.command {
        println!("{MANIFEST_JSON}");
        return Ok(());
    }
    let (Some(socket), Some(state_dir)) = (args.socket.clone(), args.state_dir.clone()) else {
        Args::command()
            .error(
                clap::error::ErrorKind::MissingRequiredArgument,
                "--socket and --state-dir are required",
            )
            .exit();
    };

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    // Lock first: a second process on this state dir exits before it touches the socket.
    let state = StateLock::open(&state_dir)?;
    let listener = bind_unix_listener(&socket)?;
    tracing::info!(
        socket = %socket.display(),
        state_dir = %state.dir().display(),
        rules = args.rules.is_some(),
        "vam-memory-broker listening"
    );
    serve_unix(listener, MemoryBroker::new()).await?;
    Ok(())
}
