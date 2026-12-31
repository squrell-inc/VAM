use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "vam-e2e", about = "VAM E2E scenarios")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

// One-shot CLI value parsed once; boxing would only add noise.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum Cmd {
    /// Validate the scenario and world-piece catalog. Runs nothing. Exit 0 clean, 1 errors, 2 usage or IO.
    Check {
        /// The catalog root (holds `scenarios/` and `world/`).
        #[arg(long, default_value = "e2e")]
        root: PathBuf,
        /// The docs pages to lint (status field, claim proofs). Default `docs/src/content/docs`,
        /// skipped when absent; an explicit path that is absent exits 2.
        #[arg(long)]
        docs: Option<PathBuf>,
        /// The README to lint. Default `<root>/../README.md`, skipped when absent.
        #[arg(long)]
        readme: Option<PathBuf>,
    },
    /// Run scenarios against a throwaway vamd. Exit 0 clean, 1 a scenario failed or was red for
    /// the wrong reason, 2 usage or IO.
    Run {
        /// The catalog root (holds `scenarios/` and `world/`).
        #[arg(long, default_value = "e2e")]
        root: PathBuf,
        #[arg(long, value_delimiter = ',')]
        scenarios: Vec<String>,
        #[arg(long, value_delimiter = ',')]
        tags: Vec<String>,
        #[arg(long)]
        all: bool,
        /// Every non-retired `needs: process` scenario.
        #[arg(long)]
        smoke: bool,
        /// Only one part of the selection, for jobs that run side by side: `2/4` is the second of
        /// four parts
        #[arg(long)]
        part: Option<vam_e2e::run_cmd::Part>,
        /// Every non-retired `needs: firecracker` scenario, on a real microVM node. Assets come
        /// from VAMD_FIRECRACKER_BIN, VAMD_JAILER_BIN, VAM_KERNEL_PATH and VAM_ROOTFS_PATH.
        #[arg(long)]
        firecracker: bool,
        /// Whole-invocation budget (300ms, 45s, 15m). Default 15m.
        #[arg(long, default_value = "15m")]
        budget: String,
        /// Step budget (300ms, 45s, 3m). Default 30s; 180s with --bench --real.
        #[arg(long)]
        step_budget: Option<String>,
        /// Scenario budget (per trial under --bench). Default 120s; 10m with --bench --real.
        #[arg(long)]
        scenario_budget: Option<String>,
        /// Output directory (default target/e2e/<runTag>).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Where vamd is (default $CARGO_TARGET_DIR/debug or target/debug).
        #[arg(long)]
        bin_dir: Option<PathBuf>,
        /// Keep the vamd state dirs after a clean run.
        #[arg(long)]
        keep: bool,
        /// Run on a persistent node state dir (the vault holds the provider key; see
        /// `vam-e2e node`). Needs VAMD_SECRETS_MASTER_KEY in the environment.
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Run the scenarios that carry a `model` block k times each and write
        /// `bench-results.json` (pass^k, pass@k, cost per success, ...).
        #[arg(long)]
        bench: bool,
        /// With --bench: use mock-model and the scenarios' `mock` blocks. Never publishable.
        #[arg(long)]
        mock: bool,
        /// With --bench: allow a model other than mock-model (it spends money).
        #[arg(long)]
        real: bool,
        /// With --bench: catalog models to run (repeat or comma-separate). Costs come from
        /// `bench/prices.json`; a new model needs an entry there first.
        #[arg(long = "model", value_delimiter = ',')]
        models: Vec<String>,
        /// With --bench: `direct` (the model maker's endpoint, default) or `vercel` (the Vercel AI
        /// Gateway, transport only: cost is still the maker's list price in `bench/prices.json`).
        #[arg(long)]
        provider: Option<String>,
        /// With --bench: aggregate recorded trials from this directory (`trials.json`); starts nothing.
        #[arg(long)]
        recorded: Option<PathBuf>,
        /// With --bench: require this pinned task-set version.
        #[arg(long)]
        task_set_version: Option<String>,
        /// With --bench: trials per (task, model), over the scenario's `model.k`.
        #[arg(short = 'k')]
        k: Option<u32>,
        /// With --bench: the harness profile every trial names (`inputs.harness.profile`).
        /// Without it no profile is sent, which is `base`. An unknown name is refused before
        /// any trial starts.
        #[arg(long)]
        profile: Option<String>,
        /// With --bench: stop starting trials once the run's cost (at `bench/prices.json`, as in
        /// the rows) passes this many USD, write what there is, and exit non-zero. A trial whose
        /// cost is unknown stops the run too. A running trial is not killed.
        #[arg(long)]
        max_usd: Option<f64>,
        /// With --bench: stop a running trial through `POST /v1/runs/{id}/stop` once its calls
        /// so far cost this many USD, or one has no known cost.
        #[arg(long)]
        stop_run_usd: Option<f64>,
        /// With --bench and --max-usd: start no trial unless this many USD of the cap are left.
        #[arg(long)]
        reserve_usd: Option<f64>,
        /// With --bench: what earlier dispatches of a task with a money total spent, in USD. A
        /// paid run of such a task needs it (0 for the first).
        #[arg(long)]
        spent_usd: Option<f64>,
        /// With --bench: run each trial as the control and once per grid name with that one
        /// switch changed (loop-detect, repair-budget, thinking-keep, tool-search,
        /// capability-map, judge). Repeat or comma-separate. `--max-usd` covers the whole grid.
        #[arg(long = "grid", value_delimiter = ',')]
        grid: Vec<String>,
        /// The live check (HH8): run each entry of this list once (default
        /// `<root>/live-checks.yaml`), its switches merged into its scenario, and write
        /// `live-results.json`, `live-report.md` and `recorded/`. Takes --mock, or --real with
        /// --model on --firecracker; --max-usd defaults to 1. Not with --bench or other selectors.
        #[arg(long, num_args = 0..=1, default_missing_value = "-")]
        live: Option<PathBuf>,
        /// With --live: only these switches (repeat or comma-separate).
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        /// With --live: the advisor entry's model; without it a real run skips that entry.
        #[arg(long)]
        advisor_model: Option<String>,
        /// With --live: the version the report names (the script passes the kit's `vam --version`).
        #[arg(long)]
        live_version: Option<String>,
        /// With --bench: run a public bench slice instead of scenarios (`bfcl`: the pinned BFCL
        /// slice, `e2e/public/bfcl-slice.yaml`, through the bench bridge). Needs --firecracker.
        #[arg(long)]
        slice: Option<String>,
        /// With --slice: `all` (default) or N, the first N slice cases.
        #[arg(long)]
        cases: Option<String>,
        /// With --slice: the `bench-cases.jsonl` of a stopped run of the same model. Its finished
        /// cases are kept in the new results and not run again; fault cases run again.
        #[arg(long)]
        resume: Option<PathBuf>,
    },
    /// Merge one run's `bench-results.json` into `bench/results/<version>.json` (by task, model,
    /// mode and profile; other rows stay as they are). Refuses a mock, recorded, synthetic or
    /// cost-capped result. Run it on the Mac in a writable checkout, once per run directory.
    BenchMerge {
        /// The run's `bench-results.json`.
        file: PathBuf,
        /// The published file (default `bench/results/<taskSetVersion>.json`).
        #[arg(long)]
        into: Option<PathBuf>,
    },
    /// Make a dated, read-only bench card from one round's GitHub job logs (bench/baselines/README.md):
    /// `<name>.md`, `<name>.json` and `<name>-cases.jsonl` in --out. Writes nothing and exits 2 on a
    /// broken or cut log, mixed commits, a repeated model, a mock log, a key-shaped string or an
    /// existing card.
    BenchCard {
        /// The card's name, `YYYY-MM-DD-<label>` (e.g. 2026-12-19-rc9-check1).
        #[arg(long)]
        name: String,
        /// A slice job's log (`gh api .../actions/jobs/<id>/logs`); once per job, in card order.
        #[arg(long, required = true)]
        log: Vec<PathBuf>,
        /// Where the card goes (default bench/baselines).
        #[arg(long, default_value = "bench/baselines")]
        out: PathBuf,
        /// Accept a mock run's log (the card says MOCK - not a baseline; never commit it).
        #[arg(long)]
        allow_mock: bool,
    },
    /// Start the bench node on a persistent state dir and leave it running, so the provider key
    /// can be added to its vault (`vam secrets set`). Needs VAMD_SECRETS_MASTER_KEY.
    Node {
        /// The state dir: the vault (`vamd.db`) and the node's admin key (`node-key`).
        #[arg(long)]
        state_dir: PathBuf,
        /// The microVM node (needs root and the lane assets), as for `run --firecracker`.
        #[arg(long)]
        firecracker: bool,
        /// Where vamd is (default $CARGO_TARGET_DIR/debug or target/debug).
        #[arg(long)]
        bin_dir: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    match Cli::parse().cmd {
        Cmd::Check { root, docs, readme } => {
            if !root.join("scenarios").is_dir() {
                eprintln!(
                    "{}: io: no `scenarios` directory (run from the repo root or pass --root)",
                    root.display()
                );
                return ExitCode::from(2);
            }
            let mut errors = vam_e2e::check::check(&root);
            for (what, p) in [("--docs", &docs), ("--readme", &readme)] {
                if let Some(p) = p {
                    if !p.exists() {
                        eprintln!("{}: io: {what} path does not exist", p.display());
                        return ExitCode::from(2);
                    }
                }
            }
            let docs_dir = docs
                .clone()
                .unwrap_or_else(|| PathBuf::from("docs/src/content/docs"));
            let readme_file = readme.clone().unwrap_or_else(|| root.join("../README.md"));
            let docs_dir = (docs.is_some() || docs_dir.is_dir()).then_some(docs_dir);
            let readme_file = (readme.is_some() || readme_file.is_file()).then_some(readme_file);
            if docs_dir.is_some() || readme_file.is_some() {
                errors.extend(vam_e2e::docs::check_docs(
                    &root,
                    docs_dir.as_deref().unwrap_or(std::path::Path::new("")),
                    readme_file.as_deref(),
                ));
            }
            if errors.is_empty() {
                let c = vam_e2e::catalog::Catalog::load(&root);
                let features = vam_e2e::docs::feature_counts(&root)
                    .map(|(n, proven, dev)| {
                        format!(", features: {n}, proven {proven}, with a developer page {dev}")
                    })
                    .unwrap_or_default();
                println!(
                    "ok: {} scenarios, {} world pieces{features}",
                    c.scenarios.len(),
                    c.pieces.len()
                );
                ExitCode::SUCCESS
            } else {
                for e in &errors {
                    println!("{e}");
                }
                println!("{} error(s)", errors.len());
                ExitCode::from(1)
            }
        }
        Cmd::BenchMerge { file, into } => {
            match vam_e2e::bench::merge_file(&file, into.as_deref(), std::path::Path::new(".")) {
                Ok(lines) => {
                    lines.iter().for_each(|l| println!("{l}"));
                    println!("{} row(s) merged", lines.len());
                    ExitCode::SUCCESS
                }
                Err(e) if e == vam_e2e::bench::SLICE_MERGE_REFUSAL => {
                    eprintln!("{e}");
                    ExitCode::from(1)
                }
                Err(e) => {
                    eprintln!("vam-e2e bench-merge: {e}");
                    ExitCode::from(2)
                }
            }
        }
        Cmd::BenchCard {
            name,
            log,
            out,
            allow_mock,
        } => ExitCode::from(vam_e2e::bench_card::run(&name, &log, &out, allow_mock) as u8),
        Cmd::Node {
            state_dir,
            firecracker,
            bin_dir,
        } => ExitCode::from(vam_e2e::run_cmd::node(vam_e2e::run_cmd::NodeOpts {
            state_dir,
            firecracker,
            bin_dir,
        }) as u8),
        Cmd::Run {
            root,
            scenarios,
            tags,
            all,
            smoke,
            part,
            firecracker,
            budget,
            step_budget,
            scenario_budget,
            out,
            bin_dir,
            keep,
            state_dir,
            bench,
            mock,
            real,
            models,
            provider,
            recorded,
            task_set_version,
            k,
            profile,
            max_usd,
            stop_run_usd,
            reserve_usd,
            spent_usd,
            grid,
            live,
            only,
            advisor_model,
            live_version,
            slice,
            cases,
            resume,
        } => {
            if (stop_run_usd.is_some() || reserve_usd.is_some())
                && (slice.is_some() || live.is_some())
            {
                eprintln!(
                    "vam-e2e run: --stop-run-usd and --reserve-usd are not for --slice or --live"
                );
                return ExitCode::from(2);
            }
            if slice.is_some() || cases.is_some() || resume.is_some() {
                let flags = vam_e2e::run_cmd::SliceFlags {
                    bench,
                    slice: slice.clone(),
                    cases: cases.clone(),
                    resume: resume.clone(),
                    firecracker,
                    mock,
                    real,
                    models: models.clone(),
                    scenarios: !scenarios.is_empty() || !tags.is_empty() || all || smoke,
                    grid: !grid.is_empty(),
                    k: k.is_some(),
                    task_set_version: task_set_version.is_some(),
                    recorded: recorded.is_some(),
                    live: live.is_some(),
                };
                let so = match vam_e2e::run_cmd::slice_flags(&flags) {
                    Ok(so) => so,
                    Err(e) => {
                        eprintln!("vam-e2e run --slice: {e}");
                        return ExitCode::from(2);
                    }
                };
                let max_usd_micro = match max_usd.map(vam_e2e::bench::parse_max_usd).transpose() {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("vam-e2e run --slice: {e}");
                        return ExitCode::from(2);
                    }
                };
                let opt = |v: Option<String>| -> Result<Option<std::time::Duration>, String> {
                    v.map(|s| vam_e2e::run_cmd::parse_budget(&s)).transpose()
                };
                let (budget, step_budget, scenario_budget) = match (
                    vam_e2e::run_cmd::parse_budget(&budget),
                    opt(step_budget),
                    opt(scenario_budget),
                ) {
                    (Ok(a), Ok(b), Ok(c)) => (a, b, c),
                    (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                        eprintln!("vam-e2e run: {e}");
                        return ExitCode::from(2);
                    }
                };
                let code = vam_e2e::bench_slice::run_slice(
                    vam_e2e::run_cmd::RunOpts {
                        root,
                        scenarios,
                        tags,
                        all,
                        smoke,
                        part,
                        firecracker,
                        budget,
                        step_budget,
                        scenario_budget,
                        out,
                        bin_dir,
                        keep,
                        state_dir,
                        bench: Some(vam_e2e::run_cmd::BenchOpts {
                            mock,
                            real,
                            models,
                            provider: provider
                                .unwrap_or_else(|| vam_e2e::bench::PROVIDER_DIRECT.to_string()),
                            profile,
                            max_usd_micro,
                            ..Default::default()
                        }),
                        live: None,
                    },
                    so,
                );
                return ExitCode::from(code as u8);
            }
            if let Some(file) = live {
                if !grid.is_empty() {
                    eprintln!("vam-e2e run --live: --grid is not for the live check");
                    return ExitCode::from(2);
                }
                if let Err(e) = vam_e2e::live::refuse_combos(&vam_e2e::live::Combos {
                    bench,
                    smoke,
                    all,
                    tags: !tags.is_empty(),
                    scenarios: !scenarios.is_empty(),
                    k: k.is_some(),
                    recorded: recorded.is_some(),
                    task_set_version: task_set_version.is_some(),
                    profile: profile.is_some(),
                }) {
                    eprintln!("vam-e2e run --live: {e}");
                    return ExitCode::from(2);
                }
                let max_usd_micro = match max_usd.map(vam_e2e::bench::parse_max_usd).transpose() {
                    Ok(v) => v.unwrap_or(vam_e2e::live::DEFAULT_CAP_MICRO),
                    Err(e) => {
                        eprintln!("vam-e2e run --live: {e}");
                        return ExitCode::from(2);
                    }
                };
                let budget = match vam_e2e::run_cmd::parse_budget(&budget) {
                    Ok(b) => b,
                    Err(e) => {
                        eprintln!("vam-e2e run: {e}");
                        return ExitCode::from(2);
                    }
                };
                let opt = |v: Option<String>| -> Result<Option<std::time::Duration>, String> {
                    v.map(|s| vam_e2e::run_cmd::parse_budget(&s)).transpose()
                };
                let (step_budget, scenario_budget) = match (opt(step_budget), opt(scenario_budget))
                {
                    (Ok(a), Ok(b)) => (a, b),
                    (Err(e), _) | (_, Err(e)) => {
                        eprintln!("vam-e2e run: {e}");
                        return ExitCode::from(2);
                    }
                };
                let file = if file.as_os_str() == "-" {
                    root.join(vam_e2e::live::LIST_FILE)
                } else {
                    file
                };
                let code = vam_e2e::run_cmd::run(vam_e2e::run_cmd::RunOpts {
                    root,
                    scenarios,
                    tags,
                    all,
                    smoke,
                    part,
                    firecracker,
                    budget,
                    step_budget,
                    scenario_budget,
                    out,
                    bin_dir,
                    keep,
                    state_dir,
                    bench: None,
                    live: Some(vam_e2e::run_cmd::LiveOpts {
                        file,
                        only,
                        mock,
                        real,
                        model: models.first().cloned(),
                        extra_models: models.len() > 1,
                        advisor_model,
                        provider: provider
                            .unwrap_or_else(|| vam_e2e::bench::PROVIDER_DIRECT.to_string()),
                        max_usd_micro,
                        version: live_version,
                    }),
                });
                return ExitCode::from(code as u8);
            }
            if !only.is_empty() || advisor_model.is_some() || live_version.is_some() {
                eprintln!("vam-e2e run: --only, --advisor-model and --live-version need --live");
                return ExitCode::from(2);
            }
            let flags = mock
                || real
                || provider.is_some()
                || !models.is_empty()
                || recorded.is_some()
                || k.is_some()
                || task_set_version.is_some()
                || profile.is_some()
                || max_usd.is_some()
                || stop_run_usd.is_some()
                || reserve_usd.is_some()
                || spent_usd.is_some()
                || !grid.is_empty();
            if flags && !bench {
                eprintln!("vam-e2e run: --mock, --real, --model, --provider, --recorded, --task-set-version, --profile, --max-usd, --stop-run-usd, --reserve-usd, --spent-usd, --grid and -k need --bench");
                return ExitCode::from(2);
            }
            let max_usd_micro = match max_usd.map(vam_e2e::bench::parse_max_usd).transpose() {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("vam-e2e run: {e}");
                    return ExitCode::from(2);
                }
            };
            if reserve_usd.is_some() && max_usd.is_none() {
                eprintln!("vam-e2e run: --reserve-usd needs --max-usd");
                return ExitCode::from(2);
            }
            let usd = |flag: &str, v: Option<f64>| {
                v.map(|v| vam_e2e::bench::parse_usd(flag, v)).transpose()
            };
            let (stop_run_micro, reserve_micro) = match (
                usd("--stop-run-usd", stop_run_usd),
                usd("--reserve-usd", reserve_usd),
            ) {
                (Ok(a), Ok(b)) => (a, b),
                (Err(e), _) | (_, Err(e)) => {
                    eprintln!("vam-e2e run: {e}");
                    return ExitCode::from(2);
                }
            };
            if spent_usd.is_some_and(|v| !v.is_finite() || v < 0.0) {
                eprintln!("vam-e2e run: --spent-usd must be 0 or above");
                return ExitCode::from(2);
            }
            let spent_before_micro = spent_usd.map(|v| (v * 1_000_000.0).round() as i64);
            let bench = bench.then(|| vam_e2e::run_cmd::BenchOpts {
                mock,
                real,
                models,
                provider: provider.unwrap_or_else(|| vam_e2e::bench::PROVIDER_DIRECT.to_string()),
                recorded,
                task_set_version,
                k,
                profile,
                max_usd_micro,
                stop_run_micro,
                reserve_micro,
                spent_before_micro,
                grid,
            });
            let budget = match vam_e2e::run_cmd::parse_budget(&budget) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("vam-e2e run: {e}");
                    return ExitCode::from(2);
                }
            };
            let opt = |v: Option<String>| -> Result<Option<std::time::Duration>, String> {
                v.map(|s| vam_e2e::run_cmd::parse_budget(&s)).transpose()
            };
            let (step_budget, scenario_budget) = match (opt(step_budget), opt(scenario_budget)) {
                (Ok(a), Ok(b)) => (a, b),
                (Err(e), _) | (_, Err(e)) => {
                    eprintln!("vam-e2e run: {e}");
                    return ExitCode::from(2);
                }
            };
            let code = vam_e2e::run_cmd::run(vam_e2e::run_cmd::RunOpts {
                root,
                scenarios,
                tags,
                all,
                smoke,
                part,
                firecracker,
                budget,
                step_budget,
                scenario_budget,
                out,
                bin_dir,
                keep,
                state_dir,
                bench,
                live: None,
            });
            ExitCode::from(code as u8)
        }
    }
}
