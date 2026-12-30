//! Benchmark harness for the `vam.memory` broker. Commands: `fetch`, `adapt` (MBM-7.2);
//! `retrieve`, `run` and `report` (MBM-7.3). `run` makes model calls and needs `--base-url` and `--yes`.

mod answer;
mod answers;
mod fetch;
mod judge;
mod locomo;
mod longmemeval;
mod model;
mod normal;
mod pipeline;
mod report;
mod retrieved;
mod run;
mod score;
mod suggest;
mod vam;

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
    /// Import the turns into a fresh state dir and recall per question: system `vam-keyword`, or
    /// with the four embedding flags `vam-hybrid` (embeds the turns first; the only network is the
    /// embeddings request). No chat model call.
    Retrieve {
        #[arg(long)]
        turns: PathBuf,
        #[arg(long)]
        questions: PathBuf,
        /// A fresh directory for the bench tenant (must not hold a tenant database already).
        #[arg(long)]
        state_dir: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[command(flatten)]
        embedding: vam_memory::cli::EmbeddingArgs,
        /// The environment variable that holds the embedding API key (`vam-hybrid` only).
        #[arg(long, default_value = "VAM_BENCH_EMBEDDING_KEY")]
        embedding_key_env: String,
    },
    /// Answer, judge, score and report. Prints the planned call count and stops without `--yes`.
    Run {
        #[arg(long, value_enum)]
        dataset: Which,
        #[arg(long)]
        questions: PathBuf,
        /// One `retrieved.jsonl` per system (repeat the flag).
        #[arg(long = "retrieved", required = true)]
        retrieved: Vec<PathBuf>,
        /// An OpenAI-compatible endpoint, e.g. `https://host/v1`. There is no default.
        #[arg(long)]
        base_url: Option<String>,
        /// The environment variable that holds the API key (never written anywhere).
        #[arg(long, default_value = "VAM_BENCH_API_KEY")]
        key_env: String,
        #[arg(long)]
        answer_model: String,
        #[arg(long)]
        judge_model: String,
        #[arg(long, default_value_t = 3)]
        runs: u32,
        /// Answers and verdicts are cached here and reused on a re-run.
        #[arg(long, default_value = "target/bench-cache")]
        cache: PathBuf,
        /// Result files and the table.
        #[arg(long, default_value = "bench/results/memory")]
        out: PathBuf,
        #[arg(long, default_value = "bench/memory/datasets.toml")]
        datasets: PathBuf,
        /// Make the planned model calls.
        #[arg(long)]
        yes: bool,
    },
    /// The free test of `suggest`: the test list through the service's search by words. No key,
    /// network or cost. Fails when the line is not passed.
    Suggest {
        /// The test list.
        #[arg(long, default_value = "bench/memory/suggest/set.json")]
        set: PathBuf,
    },
    /// The paid test of the memory note (ME7): the search by meaning and the answers with and
    /// without the note. Prints the planned calls and an upper cost, and stops, without `--yes`.
    Answers(answers::Options),
    /// Regenerate the table `README.md` from the result files in a directory.
    Report {
        #[arg(long, default_value = "bench/results/memory")]
        dir: PathBuf,
    },
}

fn git_commit() -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map_or_else(
            || "unknown".to_string(),
            |o| String::from_utf8_lossy(&o.stdout).trim().to_string(),
        )
}

fn run(args: Args) -> Result<(), String> {
    match args.command {
        Command::Suggest { set } => suggest::run(&set),
        Command::Answers(options) => answers::run(&options),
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
        Command::Retrieve {
            turns,
            questions,
            state_dir,
            out,
            embedding,
            embedding_key_env,
        } => {
            let qs = pipeline::read_questions(&questions)?;
            let rows = match embedding.config().map_err(|e| e.to_string())? {
                None => vam::retrieve(&turns, &qs, &state_dir)?,
                Some(config) => {
                    let key = std::env::var(&embedding_key_env).unwrap_or_default();
                    if key.is_empty() {
                        return Err(format!("{embedding_key_env} is not set"));
                    }
                    let embedder = vam_memory::embed::embedder_for(&config)?;
                    let hybrid = vam::Hybrid {
                        config: &config,
                        embedder: embedder.as_ref(),
                        key: &key,
                    };
                    vam::retrieve_hybrid(&turns, &qs, &state_dir, &hybrid)?
                }
            };
            normal::write_jsonl(&out, &rows)?;
            println!("retrieved for {} questions", rows.len());
            Ok(())
        }
        Command::Run {
            dataset,
            questions,
            retrieved,
            base_url,
            key_env,
            answer_model,
            judge_model,
            runs,
            cache,
            out,
            datasets,
            yes,
        } => {
            let ds = match dataset {
                Which::Locomo => judge::Dataset::Locomo,
                Which::LongmemevalS => judge::Dataset::LongmemevalS,
            };
            let text = std::fs::read_to_string(&datasets)
                .map_err(|e| format!("read {}: {e}", datasets.display()))?;
            let dataset_sha256 = fetch::parse_datasets(&text)?
                .into_iter()
                .find(|d| d.name == ds.name())
                .map(|d| d.sha256)
                .ok_or_else(|| format!("no dataset `{}` in {}", ds.name(), datasets.display()))?;
            let args = pipeline::Args {
                dataset: ds,
                dataset_sha256,
                questions,
                retrieved,
                cfg: run::Cfg {
                    runs,
                    answer_model,
                    judge_model,
                    cache,
                },
                base_url: base_url.clone(),
                yes,
                out,
                commit: git_commit(),
                date: chrono::Utc::now().format("%Y-%m-%d").to_string(),
            };
            let make = move || -> Result<Box<dyn model::ChatModel>, String> {
                let url = base_url.as_deref().unwrap_or_default();
                Ok(Box::new(model::OpenAiChat::from_env(url, &key_env)?))
            };
            let path = pipeline::run_all(&args, &make)?;
            println!("wrote {}", path.display());
            Ok(())
        }
        Command::Report { dir } => report::regenerate_readme(&dir),
    }
}

fn main() {
    if let Err(e) = run(Args::parse()) {
        eprintln!("vam-memory-bench: {e}");
        std::process::exit(1);
    }
}
