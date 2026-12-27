//! `vam-memory-broker`: the standalone HSP memory broker process.

use clap::{CommandFactory, Parser};
use std::sync::Arc;
use vam_memory::cli::{Args, Command};
use vam_memory::embed::embedder_for;
use vam_memory::manifest::manifest_json;

use vam_memory::clock::SystemClock;
use vam_memory::serve::{serve_unix, start_with};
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
    if let Some(Command::Manifest { embedding }) = &args.command {
        println!("{}", manifest_json(embedding.config()?.as_ref()));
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
    #[cfg(feature = "bench")]
    if let Some(Command::BenchEmbed {
        state_dir,
        tenant,
        embedding,
        key_env,
        batch,
    }) = &args.command
    {
        let Some(config) = embedding.config()? else {
            return Err("bench-embed needs the four embedding flags".into());
        };
        let key = std::env::var(key_env).unwrap_or_default();
        let counts = vam_memory::bench::bench_embed(state_dir, tenant, &config, &key, *batch)?;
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

    // Embedding flags, then rules, then the lock, then the socket: a bad flag or rules file exits
    // before anything listens.
    let started = start_with(&socket, &state_dir, args.rules.as_deref(), &args.embedding)?;
    tracing::info!(
        socket = %socket.display(),
        state_dir = %started.lock.dir().display(),
        rules = args.rules.is_some(),
        retention_days_unused = started.rules.retention_days_unused,
        embedding = started.embedding.is_some(),
        "vam-memory-broker listening"
    );
    let store = Store::open(
        started.lock.dir(),
        Arc::new(SystemClock),
        started.rules.retention_days_unused,
    )?;
    // `started.lock` stays alive to the end of `run`: the state lock is held while serving.
    let embedding = match &started.embedding {
        Some(config) => Some((config.clone(), embedder_for(config)?)),
        None => None,
    };
    let broker = MemoryBroker::with_embedding(store, started.rules.clone(), embedding);
    vam_memory::cleanup::start(&broker)?;
    serve_unix(started.listener, broker).await?;
    Ok(())
}
