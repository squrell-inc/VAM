//! Benchmark harness for the `vam.memory` broker. Commands: `fetch`, `adapt` (MBM-7.2); the
//! retrieval, answer, judge and report commands arrive with MBM-7.3.

mod fetch;
mod locomo;
mod longmemeval;
mod normal;

use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

type Adapter = fn(&str) -> Result<normal::Adapted, String>;

#[derive(Parser)]
#[command(
    name = "vam-memory-bench",
    about = "Benchmark harness for the vam.memory broker"
)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum Which {
    Locomo,
    LongmemevalS,
}

#[derive(Subcommand)]
enum Command {
    /// Download the pinned datasets into the cache ($VAM_BENCH_DATA, default target/bench-data).
    Fetch {
        /// The pin file.
        #[arg(long, default_value = "bench/memory/datasets.toml")]
        datasets: PathBuf,
        /// Only this dataset (`locomo` or `longmemeval_s`); default all.
        #[arg(long)]
        only: Option<String>,
    },
    /// Turn a cached dataset into `turns.jsonl` and `questions.jsonl`.
    Adapt {
        #[arg(long, value_enum)]
        dataset: Which,
        /// Source file; default the cached download.
        #[arg(long)]
        input: Option<PathBuf>,
        #[arg(long)]
        out: PathBuf,
    },
}

fn run(args: Args) -> Result<(), String> {
    match args.command {
        Command::Fetch { datasets, only } => {
            let text = std::fs::read_to_string(&datasets)
                .map_err(|e| format!("read {}: {e}", datasets.display()))?;
            let mut all = fetch::parse_datasets(&text)?;
            if let Some(o) = &only {
                all.retain(|d| &d.name == o);
                if all.is_empty() {
                    return Err(format!("no dataset `{o}` in {}", datasets.display()));
                }
            }
            let cache = fetch::cache_dir();
            for d in &all {
                let p = fetch::fetch_one(d, &cache, &fetch::https_get)?;
                println!("fetched {} -> {}", d.name, p.display());
            }
            Ok(())
        }
        Command::Adapt {
            dataset,
            input,
            out,
        } => {
            let (name, file, adapt): (&str, &str, Adapter) = match dataset {
                Which::Locomo => ("locomo", "locomo10.json", locomo::adapt),
                Which::LongmemevalS => (
                    "longmemeval_s",
                    "longmemeval_s_cleaned.json",
                    longmemeval::adapt,
                ),
            };
            let input = input.unwrap_or_else(|| fetch::cache_dir().join(file));
            let json = std::fs::read_to_string(&input)
                .map_err(|e| format!("read {} (run `fetch` first): {e}", input.display()))?;
            let a = adapt(&json)?;
            normal::write_all(&out, &a)?;
            let s = &a.summary;
            println!(
                "{name}: {} scopes, {} turns -> {} lines ({} split, {} hard-split words, {} empty skipped), {} questions",
                s.scopes, s.turns_in, s.lines_out, s.split_turns, s.hard_splits, s.empty_turns_skipped, s.questions
            );
            Ok(())
        }
    }
}

fn main() {
    if let Err(e) = run(Args::parse()) {
        eprintln!("vam-memory-bench: {e}");
        std::process::exit(1);
    }
}
