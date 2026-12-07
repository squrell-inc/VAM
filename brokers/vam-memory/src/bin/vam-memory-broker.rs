//! `vam-memory-broker`: the standalone HSP memory broker process.

use clap::{CommandFactory, Parser};
use std::sync::Arc;
use vam_memory::cli::{Args, Command};
use vam_memory::manifest::MANIFEST_JSON;

use vam_memory::clock::SystemClock;
use vam_memory::serve::{serve_unix, start};
use vam_memory::store::Store;
use vam_memory::MemoryBroker;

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
    if let Some(Command::Rebuild { state_dir }) = args.command {
        let n = vam_memory::rebuild::rebuild(&state_dir, chrono::Utc::now())?;
        println!("rebuilt {n} tenant database(s)");
        return Ok(());
    }
    #[cfg(feature = "bench")]
    if let Some(Command::Import {
        state_dir,
        tenant,
        file,
        rules,
    }) = args.command
    {
        let rules = vam_memory::rules::Rules::load(rules.as_deref())?;
        let counts = vam_memory::import::import_turns(
            &state_dir,
            &tenant,
            &file,
            &rules,
            chrono::Utc::now(),
        )?;
        println!("{counts}");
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

    // Rules, then the lock, then the socket: a bad rules file exits before anything listens.
    let started = start(&socket, &state_dir, args.rules.as_deref())?;
    tracing::info!(
        socket = %socket.display(),
        state_dir = %started.lock.dir().display(),
        rules = args.rules.is_some(),
        retention_days_unused = started.rules.retention_days_unused,
        "vam-memory-broker listening"
    );
    let store = Store::open(
        started.lock.dir(),
        Arc::new(SystemClock),
        started.rules.retention_days_unused,
    )?;
    // `started.lock` stays alive to the end of `run`: the state lock is held while serving.
    serve_unix(
        started.listener,
        MemoryBroker::new(store, started.rules.clone()),
    )
    .await?;
    Ok(())
}
