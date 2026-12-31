//! `vam-e2e run`: select, start a throwaway vamd, run each scenario, write the outputs.

use crate::api::Api;
use crate::catalog::Catalog;
use crate::driver::{run_scenario, ScenarioResult};
use crate::engine::{parse_duration, Cfg, Engine};
use crate::runner::RunTag;
use crate::scenario::{Needs, Scenario, Status};
use crate::vamd::{Vamd, VamdConfig, VamdProcess};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub struct RunOpts {
    pub root: PathBuf,
    pub scenarios: Vec<String>,
    pub tags: Vec<String>,
    pub all: bool,
    pub smoke: bool,
    /// `--part`: only this part of the selection.
    pub part: Option<Part>,
    pub firecracker: bool,
    pub budget: Duration,
    /// `--step-budget`: overrides the step budget of any run.
    pub step_budget: Option<Duration>,
    /// `--scenario-budget`: overrides the scenario budget of any run.
    pub scenario_budget: Option<Duration>,
    pub out: Option<PathBuf>,
    pub bin_dir: Option<PathBuf>,
    pub keep: bool,
    /// A persistent vamd state dir (the node's vault lives there). Needs
    /// `VAMD_SECRETS_MASTER_KEY` in the environment; the node's admin key is kept in
    /// `<dir>/node-key`.
    pub state_dir: Option<PathBuf>,
    /// `--bench`: run the `model` scenarios k times each and write `bench-results.json`.
    pub bench: Option<BenchOpts>,
    /// `--live`: the live check (HH8), each listed switch once.
    pub live: Option<LiveOpts>,
}

/// The `--live` flags (harness-hardening HH8).
#[derive(Debug, Clone, Default)]
pub struct LiveOpts {
    /// The live list (`e2e/live-checks.yaml`).
    pub file: PathBuf,
    /// `--only`: these switches only.
    pub only: Vec<String>,
    pub mock: bool,
    pub real: bool,
    /// `--model` (one model).
    pub model: Option<String>,
    /// More than one `--model` was given (refused).
    pub extra_models: bool,
    pub advisor_model: Option<String>,
    pub provider: String,
    /// The cap, micro-USD (default 1 USD).
    pub max_usd_micro: i64,
    /// `--live-version`.
    pub version: Option<String>,
}

/// A live run, ready to start: the entries in list order, each with its merged scenario (`None`
/// for an entry that is skipped), the models the node must allow, and the advisor.
pub struct LivePlan {
    pub entries: Vec<(crate::live::LiveEntry, Option<Scenario>)>,
    pub model: String,
    pub advisor: Option<String>,
    pub mock: bool,
}

impl LivePlan {
    /// Every model the run uses (the gates check them all).
    pub fn models(&self) -> Vec<String> {
        let mut m = vec![self.model.clone()];
        m.extend(self.advisor.iter().cloned());
        m
    }
}

/// The gates that need no node, then the list (HH-R142 to R144). Nothing is started.
pub fn prepare_live(cat: &Catalog, l: &LiveOpts, firecracker: bool) -> Result<LivePlan, String> {
    if l.extra_models {
        return Err("--live takes one --model".into());
    }
    let (model, mock) = match (&l.model, l.mock) {
        (Some(_), true) => return Err("--live takes --mock or --model, not both".into()),
        (None, true) => (crate::usage::MOCK_MODEL.to_string(), true),
        (Some(m), false) if m == crate::usage::MOCK_MODEL => (m.clone(), true),
        (Some(m), false) => (m.clone(), false),
        (None, false) => return Err("--live needs --mock or --model <catalog model>".into()),
    };
    let advisor = if mock { None } else { l.advisor_model.clone() };
    if let Some(a) = &advisor {
        if a == &model {
            return Err(format!("--advisor-model `{a}` must differ from --model"));
        }
    }
    if !mock {
        let mut models = vec![model.clone()];
        models.extend(advisor.iter().cloned());
        crate::bench::check_models(
            &models,
            l.real,
            &vam_inference::ModelCatalog::new(),
            firecracker,
            &l.provider,
        )?;
    }
    let list = crate::live::load(&l.file)?;
    let problems = crate::live::lint(&list, cat, &l.file.display().to_string());
    if let Some(p) = problems.first() {
        return Err(format!("{}: {}", p.path, p.message));
    }
    let mut entries = Vec::new();
    for e in crate::live::select(&list, &l.only)? {
        if e.switch == crate::live::ADVISOR_SWITCH && !mock && advisor.is_none() {
            entries.push((e.clone(), None));
            continue;
        }
        let (path, _) = cat
            .scenarios
            .iter()
            .find(|(_, s)| s.id == e.scenario)
            .ok_or_else(|| format!("scenario `{}` is not in the catalog", e.scenario))?;
        let yaml =
            std::fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
        entries.push((e.clone(), Some(crate::live::live_scenario(&yaml, e)?)));
    }
    Ok(LivePlan {
        entries,
        model,
        advisor,
        mock,
    })
}

/// Whether a selected scenario runs on this lane's node. Bench tasks are written for a process
/// node; on the microVM lane they run on the vm node (the mock and the real model are served by
/// vamd either way). A live entry runs on the lane's node whatever its `needs` (HH-R143), and so
/// does an `onlyNamed` scenario: whoever names it chose the node.
pub fn lane_ok(s: &Scenario, firecracker: bool, bench: bool, live: bool) -> bool {
    s.needs == node_needs(firecracker)
        || (bench && firecracker && s.model.is_some())
        || live
        || s.only_named
}

/// The first failing step of a result, for the live report.
fn live_failure(r: &ScenarioResult) -> String {
    let pos = match &r.outcome {
        crate::runner::Outcome::Failed { position, .. } => position.clone(),
        _ => String::new(),
    };
    let mut t = format!("{pos}: expected {}; saw {}", r.expected, r.observed);
    if t.len() > 300 {
        let mut cut = 300;
        while !t.is_char_boundary(cut) {
            cut -= 1;
        }
        t.truncate(cut);
        t.push_str("...");
    }
    t
}

/// The `--bench` flags.
#[derive(Debug, Clone, Default)]
pub struct BenchOpts {
    /// Use the scenario's `mock` block and `mock-model`; the results are never publishable.
    pub mock: bool,
    /// Allow a model other than `mock-model` (it spends money).
    pub real: bool,
    /// Catalog models to run; `mock-model` with `--mock`.
    pub models: Vec<String>,
    /// `direct` (the maker's endpoint) or `vercel` (the Vercel AI Gateway, transport only).
    pub provider: String,
    /// Aggregate recorded trials instead of running anything.
    pub recorded: Option<PathBuf>,
    /// Require this task-set version (it must be pinned in `task-sets.yaml`).
    pub task_set_version: Option<String>,
    /// Trials per (task, model), over the scenario's `model.k`.
    pub k: Option<u32>,
    /// The harness profile every trial's chat names; none sends no profile (`base`).
    pub profile: Option<String>,
    /// Stop starting trials once the run's cost passes this many micro-USD.
    pub max_usd_micro: Option<i64>,
    /// `--stop-run-usd`: stop a running trial once its calls cost this many micro-USD.
    pub stop_run_micro: Option<i64>,
    /// `--reserve-usd`: start no trial unless this much of the cap is left.
    pub reserve_micro: Option<i64>,
    /// `--spent-usd`: what earlier dispatches of a guarded task spent, in micro-USD.
    pub spent_before_micro: Option<i64>,
    /// `--grid` names: each trial also runs once per name with that one switch changed.
    pub grid: Vec<String>,
}

/// The flags a `--slice` run was given, before any build or node start (BB-R29).
#[derive(Debug, Clone, Default)]
pub struct SliceFlags {
    pub bench: bool,
    pub slice: Option<String>,
    pub cases: Option<String>,
    pub resume: Option<PathBuf>,
    pub firecracker: bool,
    pub mock: bool,
    pub real: bool,
    pub models: Vec<String>,
    /// `--scenarios`, `--tags`, `--all` or `--smoke`.
    pub scenarios: bool,
    pub grid: bool,
    pub k: bool,
    pub task_set_version: bool,
    pub recorded: bool,
    pub live: bool,
}

/// A checked `--slice` run.
#[derive(Debug, Clone, PartialEq)]
pub struct SliceOpts {
    /// `bfcl`.
    pub slice: String,
    /// `None` = all; `Some(n)` = the first n slice cases.
    pub cases: Option<usize>,
    /// Case lines of a stopped run whose finished cases are kept.
    pub resume: Option<PathBuf>,
    pub mock: bool,
    /// The one model (`mock-model` with `--mock`).
    pub model: String,
}

/// The slices `--slice` knows.
pub const SLICES: &[&str] = &["bfcl"];

/// Checks a `--slice` run's flags; `Err` is the one-line reason (exit 2, nothing built or started).
pub fn slice_flags(f: &SliceFlags) -> Result<SliceOpts, String> {
    let Some(slice) = f.slice.clone() else {
        let flag = if f.cases.is_some() {
            "--cases"
        } else {
            "--resume"
        };
        return Err(format!("{flag} needs --slice"));
    };
    if !SLICES.contains(&slice.as_str()) {
        return Err(format!(
            "unknown slice `{slice}` (slices: {})",
            SLICES.join(", ")
        ));
    }
    if !f.bench {
        return Err("--slice needs --bench".into());
    }
    if f.live {
        return Err("--slice is not for the live check".into());
    }
    for (given, flag) in [
        (f.scenarios, "--scenarios, --tags, --all or --smoke"),
        (f.grid, "--grid"),
        (f.k, "-k"),
        (f.task_set_version, "--task-set-version"),
        (f.recorded, "--recorded"),
    ] {
        if given {
            return Err(format!(
                "{flag} is not for a slice run (the slice picks its own cases, once each)"
            ));
        }
    }
    if !f.firecracker {
        return Err(
            "--slice needs --firecracker (the bench node runs real models in microVMs)".into(),
        );
    }
    let model = match (f.mock, f.real, f.models.as_slice()) {
        (true, false, _) => crate::usage::MOCK_MODEL.to_string(),
        (false, true, [m]) => m.clone(),
        (false, true, []) => return Err("--real needs --model <catalog model>".into()),
        (false, true, _) => return Err("a slice run takes one --model".into()),
        (true, true, _) => return Err("--mock and --real together".into()),
        (false, false, _) => return Err("--slice needs --mock, or --real with --model".into()),
    };
    let cases = match f.cases.as_deref() {
        None | Some("all") => None,
        Some(n) => match n.parse::<usize>() {
            Ok(n) if (1..=200).contains(&n) => Some(n),
            _ => {
                return Err(format!(
                    "--cases must be `all` or a number from 1 to 200, not `{n}`"
                ))
            }
        },
    };
    Ok(SliceOpts {
        slice,
        cases,
        resume: f.resume.clone(),
        mock: f.mock,
        model,
    })
}

/// A profile name must be one `vam-spec` knows; refused before any trial (nothing is spent).
pub fn check_profile(name: &str) -> Result<(), String> {
    if vam_spec::harness::profile(name).is_some() {
        return Ok(());
    }
    let known: Vec<&str> = vam_spec::harness::PROFILES.iter().map(|p| p.name).collect();
    Err(format!(
        "unknown --profile `{name}` (profiles: {})",
        known.join(", ")
    ))
}

/// The scenario layer a node of this mode runs.
pub fn node_needs(firecracker: bool) -> Needs {
    if firecracker {
        Needs::Firecracker
    } else {
        Needs::Process
    }
}

/// The effective uid in the text of `/proc/<pid>/status` (`Uid: real effective saved fs`).
pub fn euid_from_status(status: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// The microVM lane runs vamd with the jailer on, which needs root (and the VMM probe
/// reads `/proc/<pid>/root` of a process that is not the runner's). Class `env`:
/// nothing about the product is wrong, the lane was started wrongly.
pub fn require_root_for_jailer(euid: Option<u32>) -> Result<(), String> {
    match euid {
        Some(0) => Ok(()),
        other => Err(format!(
            "--firecracker needs root (euid is {}): the node runs the jailer, which needs it. \
             Build as your user, then run with `sudo env \"PATH=$PATH\" <the VAMD_*/VAM_* variables> VAM_E2E_SKIP_BUILD=1 \
             VAM_E2E_VAMD=<a default vamd build> scripts/e2e/run.sh --firecracker` (class env)",
            other
                .map(|u| u.to_string())
                .unwrap_or_else(|| "unknown".into())
        )),
    }
}

/// The lane assets vamd needs for microVMs, from the environment (the `VAMD_*` name, else its
/// `VAM_*` twin). Every one must be an existing file.
pub fn lane_assets() -> Result<Vec<(String, String)>, String> {
    lane_assets_from(|k| std::env::var(k).ok())
}

pub fn lane_assets_from(
    get: impl Fn(&str) -> Option<String>,
) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for (vamd_name, alt) in [
        ("VAMD_FIRECRACKER_BIN", Some("VAM_FIRECRACKER_BIN")),
        ("VAMD_JAILER_BIN", Some("VAM_JAILER_BIN")),
        ("VAM_KERNEL_PATH", None),
        ("VAM_ROOTFS_PATH", None),
    ] {
        let v = get(vamd_name)
            .or_else(|| alt.and_then(&get))
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                format!("--firecracker needs {vamd_name} (scripts/e2e/firecracker-assets.sh)")
            })?;
        if !std::path::Path::new(&v).is_file() {
            return Err(format!("{vamd_name}={v} is not a file"));
        }
        out.push((vamd_name.to_string(), v));
    }
    Ok(out)
}

/// Lane diagnostics switches the runner forwards to `vamd` (which starts from a cleared
/// environment): the guest serial console, keeping each VMM's stdout/stderr, the host
/// phase timer, and the golden bake soak (re-bakes at startup, lane only).
pub fn lane_diag_env_from(get: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    [
        "VAM_SERIAL_CONSOLE",
        "VAM_KEEP_VM_LOGS",
        "VAM_TIMING",
        "VAM_GOLDEN_BAKE_SOAK",
    ]
    .into_iter()
    .filter_map(|k| get(k).filter(|v| !v.is_empty()).map(|v| (k.to_string(), v)))
    .collect()
}

/// How long the runner waits for `vamd` to answer in microVM mode: 90 s for the first
/// bake, plus 30 s per soak re-bake when `VAM_GOLDEN_BAKE_SOAK` is a positive number.
pub fn lane_health_timeout(soak: Option<String>) -> Duration {
    let n = soak
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(0)
        .min(50);
    Duration::from_secs(90 + 30 * n)
}

/// `n` bytes from the OS CSPRNG (`/dev/urandom`), hex-encoded. For keys that guard a vault; an
/// error, never a weaker fallback.
pub fn os_random_hex(n: usize) -> Result<String, String> {
    use std::io::Read;
    let mut buf = vec![0u8; n];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .map_err(|e| format!("cannot read /dev/urandom for the node key: {e}"))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

fn rand_hex(n: usize) -> String {
    let mut s = String::new();
    while s.len() < n {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        s.push_str(&format!("{:016x}", h.finish()));
    }
    s.truncate(n);
    s
}

/// One of several equal parts of a selection, for jobs that run side by side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    index: usize,
    of: usize,
}

impl std::str::FromStr for Part {
    type Err = String;

    /// `2/4`: the second of four parts.
    fn from_str(s: &str) -> Result<Self, String> {
        let part = s.split_once('/').and_then(|(index, of)| {
            Some(Part {
                index: index.parse().ok()?,
                of: of.parse().ok()?,
            })
        });
        match part {
            Some(p) if (1..=p.of).contains(&p.index) => Ok(p),
            _ => Err(format!("`{s}` is not a part like 2/4")),
        }
    }
}

impl Part {
    /// Every `of`-th entry, so that neighbours, which often are alike, go to different parts.
    fn of_list<T>(self, all: Vec<T>) -> Vec<T> {
        all.into_iter()
            .skip(self.index - 1)
            .step_by(self.of)
            .collect()
    }
}

/// The scenarios a selection names, or a usage error.
pub fn select<'a>(c: &'a Catalog, o: &RunOpts) -> Result<Vec<&'a Scenario>, String> {
    if o.firecracker && o.smoke {
        return Err("--firecracker and --smoke run different nodes; pass one".into());
    }
    if o.scenarios.is_empty() && o.tags.is_empty() && !o.all && !o.smoke && !o.firecracker {
        return Err("pass one of --scenarios, --tags, --all, --smoke or --firecracker".into());
    }
    for id in &o.scenarios {
        if !c.scenarios.iter().any(|(_, s)| &s.id == id) {
            return Err(format!("unknown scenario `{id}`"));
        }
    }
    for t in &o.tags {
        if !crate::scenario::TAGS.contains(&t.as_str()) {
            return Err(format!("unknown tag `{t}` (tags are areas)"));
        }
    }
    let selected = c
        .scenarios
        .iter()
        .map(|(_, s)| s)
        .filter(|s| {
            o.scenarios.contains(&s.id)
                || (!s.only_named
                    && (o.all
                        || s.tags.iter().any(|t| o.tags.contains(t))
                        || (o.smoke
                            && s.needs == Needs::Process
                            && s.status != Status::Retired
                            && !s.tags.iter().any(|t| t == "slow"))
                        // `--firecracker --scenarios a,b` runs exactly those, not the lane too.
                        || (o.firecracker
                            && o.scenarios.is_empty()
                            && s.needs == Needs::Firecracker
                            && s.status != Status::Retired)))
        })
        .collect();
    Ok(match o.part {
        Some(part) => part.of_list(selected),
        None => selected,
    })
}

/// The `--bench` scenarios: those with a `model` block that are not retired, narrowed by
/// `--scenarios` and `--tags` when given.
pub fn select_bench<'a>(c: &'a Catalog, o: &RunOpts) -> Result<Vec<&'a Scenario>, String> {
    for id in &o.scenarios {
        if !c.scenarios.iter().any(|(_, s)| &s.id == id) {
            return Err(format!("unknown scenario `{id}`"));
        }
    }
    let narrowed = !o.scenarios.is_empty() || !o.tags.is_empty();
    let v: Vec<&Scenario> = c
        .scenarios
        .iter()
        .map(|(_, s)| s)
        .filter(|s| s.model.is_some() && s.status != Status::Retired)
        .filter(|s| {
            o.scenarios.contains(&s.id)
                || (!s.only_named && (!narrowed || s.tags.iter().any(|t| o.tags.contains(t))))
        })
        .collect();
    if v.is_empty() {
        return Err("no scenario with a `model` block is selected".into());
    }
    Ok(v)
}

/// The models a bench run uses, after the gates that need no node (catalog, `--real`, the lane).
/// The node-side gates (`guestMode`, the credential) run once the node is up.
pub fn bench_models(b: &BenchOpts, firecracker: bool) -> Result<Vec<String>, String> {
    let models = if !b.models.is_empty() {
        b.models.clone()
    } else if b.mock {
        vec![crate::usage::MOCK_MODEL.to_string()]
    } else {
        return Err("--bench needs --mock or --model <catalog model>".into());
    };
    crate::bench::check_models(
        &models,
        b.real,
        &vam_inference::ModelCatalog::new(),
        firecracker,
        &b.provider,
    )?;
    Ok(models)
}

/// The task-set version of a selection: `--task-set-version`, else the one version every
/// selected scenario names. Refused unless pinned, and every task must be in the set.
pub fn bench_version(
    sets: &crate::bench::TaskSets,
    selected: &[&Scenario],
    want: Option<&str>,
) -> Result<String, String> {
    let mut versions: Vec<&str> = selected
        .iter()
        .filter_map(|s| s.model.as_ref().map(|m| m.version.as_str()))
        .collect();
    versions.sort();
    versions.dedup();
    let version = match (want, versions.as_slice()) {
        (Some(v), _) => v.to_string(),
        (None, [v]) => v.to_string(),
        (None, vs) => {
            return Err(format!(
                "task-set versions disagree across the selection ({}); pass --task-set-version",
                vs.join(", ")
            ))
        }
    };
    for s in selected {
        let m = s.model.as_ref().expect("selected for a model block");
        sets.check(&version, &m.task)?;
        if m.version != version {
            return Err(format!(
                "scenario `{}` is in task-set version `{}`, not `{version}`",
                s.id, m.version
            ));
        }
    }
    Ok(version)
}

/// The guards of a paid run, from the strictest task that carries them.
struct Guarded {
    bound: crate::bench::CallBound,
    stop_micro: i64,
    before_micro: i64,
    total_micro: i64,
    /// The task's total less what was spent before.
    left_micro: i64,
}

fn money_guard(
    run_list: &[&Scenario],
    models: &[String],
    before_micro: Option<i64>,
) -> Result<Option<Guarded>, String> {
    let Some(money) = run_list
        .iter()
        .filter_map(|s| s.model.as_ref()?.money)
        .min_by(|a, b| a.total_usd.total_cmp(&b.total_usd))
    else {
        return Ok(None);
    };
    let before_micro = before_micro.ok_or(
        "this task has a total over all dispatches: pass --spent-usd (spent_usd), 0 for the first",
    )?;
    let total_micro = crate::bench::parse_usd("totalUsd", money.total_usd)?;
    Ok(Some(Guarded {
        bound: crate::bench::CallBound::of(&money, models)?,
        stop_micro: crate::bench::parse_usd("stopRunUsd", money.stop_run_usd)?,
        before_micro,
        total_micro,
        left_micro: total_micro.saturating_sub(before_micro).max(0),
    }))
}

/// `--bench --recorded DIR`: aggregates saved trials, starts nothing.
fn run_recorded(o: &RunOpts, b: &BenchOpts, dir: &std::path::Path) -> i32 {
    let sets_file = {
        let root = o.root.join(crate::bench::TASK_SETS_FILE);
        if root.is_file() {
            root
        } else {
            dir.join(crate::bench::TASK_SETS_FILE)
        }
    };
    let catalog = vam_inference::ModelCatalog::new();
    let res = crate::bench::TaskSets::load(&sets_file)
        .and_then(|sets| crate::bench::replay(dir, &sets, b.task_set_version.as_deref(), &catalog));
    let res = match res {
        Ok(r) => r,
        Err(e) => {
            eprintln!("vam-e2e run --bench: {e}");
            return 2;
        }
    };
    let out = o
        .out
        .clone()
        .unwrap_or_else(|| PathBuf::from("target/e2e").join(format!("bench-{}", rand_hex(6))));
    match crate::bench::write_results(&res, &out, std::path::Path::new(".")) {
        Ok(files) => {
            for f in files {
                println!("wrote {}", f.display());
            }
            println!(
                "bench (recorded, synthetic, not publishable): {} row(s), task-set {}",
                res["rows"].as_array().map(Vec::len).unwrap_or(0),
                res["taskSetVersion"].as_str().unwrap_or("")
            );
            0
        }
        Err(e) => {
            eprintln!("vam-e2e run --bench: {}: {e}", out.display());
            2
        }
    }
}

/// The vamd binary: `VAM_E2E_VAMD`, else `vamd` in the bin dir (`--bin-dir`, `VAM_E2E_BIN_DIR`,
/// `$CARGO_TARGET_DIR/debug`).
pub fn vamd_binary(bin_dir: &Option<PathBuf>) -> PathBuf {
    let bin_dir = bin_dir
        .clone()
        .or_else(|| std::env::var_os("VAM_E2E_BIN_DIR").map(PathBuf::from))
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var("CARGO_TARGET_DIR").unwrap_or_else(|_| "target".into()))
                .join("debug")
        });
    std::env::var_os("VAM_E2E_VAMD")
        .map(PathBuf::from)
        .unwrap_or_else(|| bin_dir.join("vamd"))
}

/// `vam-e2e node`: the bench node on a persistent state dir, left running so the owner can add
/// the provider key to its vault with `vam secrets set`. The runner never sees the key.
pub struct NodeOpts {
    pub state_dir: PathBuf,
    pub firecracker: bool,
    pub bin_dir: Option<PathBuf>,
}

pub fn node(o: NodeOpts) -> i32 {
    let (key, master_key) =
        match persistent_node(&Some(o.state_dir.clone()), |k| std::env::var(k).ok()) {
            Ok(Some(v)) => v,
            Ok(None) => unreachable!("a state dir was given"),
            Err(e) => {
                eprintln!("vam-e2e node: {e}");
                return 2;
            }
        };
    let extra_env = match node_env(o.firecracker) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("vam-e2e node: {e}");
            return 2;
        }
    };
    let vamd_bin = vamd_binary(&o.bin_dir);
    if !vamd_bin.is_file() {
        eprintln!(
            "vam-e2e node: {} not found. Build it first",
            vamd_bin.display()
        );
        return 2;
    }
    let dir = o.state_dir.join("node");
    let scripts = o.state_dir.join("mock-scripts");
    if let Err(e) = std::fs::create_dir_all(&scripts) {
        eprintln!("vam-e2e node: {}: {e}", scripts.display());
        return 2;
    }
    let mut vamd = match VamdProcess::new(VamdConfig {
        bin: vamd_bin,
        dir,
        scripts_dir: scripts,
        key: key.clone(),
        extra_env,
        snapshot_restore: o.firecracker,
        state_dir: Some(o.state_dir.clone()),
        master_key,
    }) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("vam-e2e node: {e}");
            return 2;
        }
    };
    if let Err(e) = vamd.start() {
        eprintln!("vam-e2e node: {e}");
        return 2;
    }
    let base = vamd.base_url();
    let ca = vamd.ca_path();
    let api = Api::with_ca_path(&base, &key, "node", ca.clone());
    let wait = if o.firecracker {
        lane_health_timeout(std::env::var("VAM_GOLDEN_BAKE_SOAK").ok())
    } else {
        Duration::from_secs(30)
    };
    let t = Instant::now();
    while !api.healthy() {
        if !vamd.alive() || t.elapsed() > wait {
            eprintln!(
                "vam-e2e node: vamd did not come up. Log tail:\n{}",
                vamd.log_tail(15)
            );
            vamd.stop();
            return 2;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let ca_path = ca.map(|p| p.display().to_string()).unwrap_or_default();
    let key_file = o.state_dir.join("node-key");
    println!("node up: {base}");
    println!("add the provider key (in another shell; the value is read from your own variable):");
    println!(
        "  VAM_CA_FILE={ca_path} vam secrets set anthropic/api-key --from-env ANTHROPIC_API_KEY \\\n    --scope org --host {base} --token \"$(cat {})\"",
        key_file.display()
    );
    println!(
        "then press Enter here to stop the node. The key stays in {}/vamd.db.",
        o.state_dir.display()
    );
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    while vamd.alive() && !stop.load(std::sync::atomic::Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(300));
    }
    let died = !vamd.alive();
    vamd.stop();
    if died {
        eprintln!(
            "vam-e2e node: vamd exited. Log tail:\n{}",
            vamd.log_tail(15)
        );
        return 1;
    }
    println!("node stopped");
    0
}

/// The base manifest a process node is given as `VAM_BASE_MANIFEST` (relative to the repo root,
/// where `scripts/e2e/run.sh` runs).
const BASE_MANIFEST_FIXTURE: &str = "e2e/world/fixtures/base/standard.base.json";

/// The `file://` package mirror every node is given as `VAMD_PACKAGE_MIRRORS`, and the image
/// manifests a process node is given as `VAMD_IMAGES_DIR` (relative to the repo root). A node
/// that does not read them yet ignores them.
const PACKAGE_MIRROR_FIXTURE: &str = "e2e/world/fixtures/package-mirror";
const IMAGES_FIXTURE: &str = "e2e/world/fixtures/images";

/// The environment the node needs on this lane (assets and diagnostics on the microVM lane).
pub fn node_env(firecracker: bool) -> Result<Vec<(String, String)>, String> {
    let mut extra_env = Vec::new();
    if firecracker {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        require_root_for_jailer(euid_from_status(&status))?;
        extra_env.extend(lane_assets()?);
        // The extra images the lane built (`firecracker-assets.sh`): vamd starts from a cleared
        // environment, so the folder is passed on by name.
        if let Some(dir) = std::env::var("VAMD_IMAGES_DIR")
            .ok()
            .filter(|d| std::path::Path::new(d).is_dir())
        {
            extra_env.push(("VAMD_IMAGES_DIR".to_string(), dir));
        }
        extra_env.extend(lane_diag_env_from(|k| std::env::var(k).ok()));
    } else {
        if let Ok(v) = std::env::var("VAMD_PROCESS_GUEST_BIN") {
            extra_env.push(("VAMD_PROCESS_GUEST_BIN".to_string(), v));
        }
        // A process node has no image, so it reports the base manifest it is given (a fixture).
        // The microVM lane reads the manifest beside its real image and never sets this.
        let manifest = std::path::Path::new(BASE_MANIFEST_FIXTURE);
        if let Ok(abs) = std::fs::canonicalize(manifest) {
            extra_env.push((
                "VAM_BASE_MANIFEST".to_string(),
                abs.to_string_lossy().into_owned(),
            ));
        }
        // The held images of a process node are fixture manifests too.
        if let Ok(abs) = std::fs::canonicalize(IMAGES_FIXTURE) {
            extra_env.push((
                "VAMD_IMAGES_DIR".to_string(),
                abs.to_string_lossy().into_owned(),
            ));
        }
    }
    // Skill packages come from a local mirror on every lane: no scenario reaches the internet.
    if let Ok(abs) = std::fs::canonicalize(PACKAGE_MIRROR_FIXTURE) {
        if let Some(value) = package_mirrors_value(&abs) {
            extra_env.push(("VAMD_PACKAGE_MIRRORS".to_string(), value));
        }
    }
    Ok(extra_env)
}

/// The `VAMD_PACKAGE_MIRRORS` value for a mirror directory: `file://` URLs built with
/// `Url::from_directory_path`, which percent-encodes the path (a `%`, `#`, `?` or space in a repo
/// path would otherwise make an invalid value). It leaves a comma alone, and a comma is the list
/// separator, so it is written `%2C` by hand.
fn package_mirrors_value(mirror: &std::path::Path) -> Option<String> {
    let url = |sub: &str| {
        reqwest::Url::from_directory_path(mirror.join(sub))
            .ok()
            .map(|u| u.to_string().replace(',', "%2C"))
    };
    Some(format!("pypi={},npm={}", url("pypi/simple")?, url("npm")?))
}

/// For a persistent state dir: the node's admin key (kept in `<dir>/node-key`, mode 0600, made
/// on first use) and the vault master key, which must come from the environment and must not
/// be the built-in test constant. `None` without a state dir (a throwaway node).
pub fn persistent_node(
    state_dir: &Option<PathBuf>,
    get_env: impl Fn(&str) -> Option<String>,
) -> Result<Option<(String, Option<String>)>, String> {
    let Some(dir) = state_dir else {
        return Ok(None);
    };
    let master =
        crate::bench::persistent_master_key(get_env("VAMD_SECRETS_MASTER_KEY").as_deref())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join("node-key");
    let key = match std::fs::read_to_string(&path) {
        Ok(k) if !k.trim().is_empty() => k.trim().to_string(),
        _ => {
            let k = format!("vam_sk_e2e_{}", os_random_hex(32)?);
            write_private(&path, &k).map_err(|e| format!("{}: {e}", path.display()))?;
            k
        }
    };
    Ok(Some((key, Some(master))))
}

fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(text.as_bytes())
}

/// Exit code: 0 clean, 1 a scenario failed or was red for the wrong reason, 2 usage or IO.
pub fn run(o: RunOpts) -> i32 {
    if let Some(b) = &o.bench {
        if let Some(dir) = &b.recorded {
            return run_recorded(&o, b, dir);
        }
    }
    // A persistent node's master key is checked first, before anything is read, built or
    // created: a bad key is refused on its own.
    if o.state_dir.is_some() {
        if let Err(e) = crate::bench::persistent_master_key(
            std::env::var("VAMD_SECRETS_MASTER_KEY").ok().as_deref(),
        ) {
            eprintln!("vam-e2e run: {e}");
            return 2;
        }
    }
    let cat = Catalog::load(&o.root);
    let mut errors = cat.errors.clone();
    errors.extend(crate::check::check(&o.root));
    if !errors.is_empty() {
        for e in &errors {
            eprintln!("{e}");
        }
        eprintln!("catalog has {} error(s); run `vam-e2e check`", errors.len());
        return 2;
    }
    let mut bench_plan: Option<(Vec<String>, String)> = None;
    let live_plan = match &o.live {
        Some(l) => match prepare_live(&cat, l, o.firecracker) {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("vam-e2e run --live: {e}");
                return 2;
            }
        },
        None => None,
    };
    let selected = match (&live_plan, &o.bench) {
        (Some(p), _) => p.entries.iter().filter_map(|(_, s)| s.as_ref()).collect(),
        (None, b) => match b {
            Some(b) => {
                let r = select_bench(&cat, &o).and_then(|sel| {
                    if let Some(p) = &b.profile {
                        check_profile(p)?;
                    }
                    if !b.grid.is_empty() {
                        crate::grid::parse(&b.grid, b.profile.as_deref())?;
                    }
                    let models = bench_models(b, o.firecracker)?;
                    let sets =
                        crate::bench::TaskSets::load(&o.root.join(crate::bench::TASK_SETS_FILE))?;
                    let version = bench_version(&sets, &sel, b.task_set_version.as_deref())?;
                    bench_plan = Some((models, version));
                    Ok(sel)
                });
                match r {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("vam-e2e run --bench: {e}");
                        return 2;
                    }
                }
            }
            None => match select(&cat, &o) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("vam-e2e run: {e}");
                    return 2;
                }
            },
        },
    };
    let tag = rand_hex(6);
    let out = o
        .out
        .clone()
        .unwrap_or_else(|| PathBuf::from("target/e2e").join(&tag));
    if let Err(e) = std::fs::create_dir_all(out.join("briefs")) {
        eprintln!("vam-e2e run: {}: {e}", out.display());
        return 2;
    }
    let out = std::fs::canonicalize(&out).unwrap_or(out);

    let vamd_bin = vamd_binary(&o.bin_dir);
    if !vamd_bin.is_file() {
        eprintln!(
            "vam-e2e run: {} not found. Build it first (scripts/e2e/run.sh does)",
            vamd_bin.display()
        );
        return 2;
    }

    let (run_list, skipped): (Vec<&Scenario>, Vec<&Scenario>) =
        selected.into_iter().partition(|s| {
            // Bench tasks are written for a process node; on the microVM lane they run on the
            // vm node (the mock and the real model are served by vamd either way).
            lane_ok(s, o.firecracker, o.bench.is_some(), live_plan.is_some())
                && s.status != Status::Retired
        });
    let skipped: Vec<(String, String)> = skipped
        .iter()
        .map(|s| {
            let why = if s.status == Status::Retired {
                "retired".to_string()
            } else {
                format!("needs {:?}", s.needs).to_lowercase()
            };
            println!("{:<20} {}  ({why})", "SKIP", s.id);
            (s.id.clone(), why)
        })
        .collect();

    let scripts = out.join("mock-scripts");
    if let Err(e) = crate::mock::write_scripts(&scripts, &run_list) {
        eprintln!("vam-e2e run: mock scripts: {e}");
        return 2;
    }
    let key = format!("vam_sk_e2e_{}", rand_hex(32));
    let (key, master_key) = match persistent_node(&o.state_dir, |k| std::env::var(k).ok()) {
        Ok(v) => v.unwrap_or((key, None)),
        Err(e) => {
            eprintln!("vam-e2e run: {e}");
            return 2;
        }
    };
    let mut extra_env = match node_env(o.firecracker) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("vam-e2e run: {e}");
            return 2;
        }
    };
    // A paid run of a task with money guards (FA-R430).
    let guarded = match (&o.bench, &bench_plan) {
        (Some(b), Some((models, _))) if !b.mock => {
            match money_guard(&run_list, models, b.spent_before_micro) {
                Ok(g) => g,
                Err(e) => {
                    eprintln!("vam-e2e run --bench: {e}");
                    return 2;
                }
            }
        }
        _ => None,
    };
    if let Some(g) = &guarded {
        extra_env.push((
            "VAMD_MAX_OUTPUT_TOKENS".to_string(),
            g.bound.output_tokens.to_string(),
        ));
    }
    // The mock providers connector scenarios use start before vamd, so vamd can be told where
    // they are.
    let uses_mocks = run_list.iter().any(|s| {
        s.given.iter().any(|g| {
            cat.piece(g.piece())
                .is_some_and(|w| w.kind == crate::world::PieceKind::MockProvider)
        })
    });
    let connector_mocks = if uses_mocks {
        // One listener per host a `declared` piece's test file names: the seam maps an https
        // origin to one listener and is fixed when vamd starts.
        let declared_hosts = match crate::engine::connectors::declared_hosts(
            run_list
                .iter()
                .flat_map(|s| s.given.iter())
                .filter_map(|g| cat.piece(g.piece())),
        ) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("vam-e2e run: declared mock providers: {e}");
                return 2;
            }
        };
        match crate::engine::connectors::Mocks::start_with(&declared_hosts) {
            Ok(m) => {
                extra_env.extend(crate::engine::connectors::node_env(&m));
                Some(m)
            }
            Err(e) => {
                eprintln!("vam-e2e run: mock providers: {e}");
                return 2;
            }
        }
    } else {
        None
    };
    // Marketplace repositories: the runner makes them under `<out>/marketplaces`; the node is told
    // which https URL stands for which repository only once vamd knows the seam key.
    let marketplace_root = out.join("marketplaces");
    let mut marketplace_server = None;
    if crate::engine::connectors::PASS_MARKETPLACE_SEAM {
        let used: Vec<crate::world::WorldPiece> = run_list
            .iter()
            .flat_map(|s| s.given.iter())
            .filter_map(|g| cat.piece(g.piece()).cloned())
            .filter(|w| w.kind == crate::world::PieceKind::GitMarketplace)
            .collect();
        if used.iter().any(|w| w.needs_key) {
            match crate::git_server::GitServer::start(marketplace_root.clone()) {
                Ok(s) => marketplace_server = Some(s),
                Err(e) => {
                    eprintln!("vam-e2e run: marketplace server: {e}");
                    return 2;
                }
            }
        }
        if !used.is_empty() {
            extra_env.push((
                crate::engine::connectors::MARKETPLACE_SEAM_ENV.to_string(),
                crate::engine::marketplace::seam_json(
                    used.iter(),
                    &marketplace_root,
                    marketplace_server.as_ref().map(|s| s.base.as_str()),
                ),
            ));
        }
    }
    let mut vamd = match VamdProcess::new(VamdConfig {
        bin: vamd_bin.clone(),
        dir: out.join("vamd"),
        scripts_dir: scripts,
        key: key.clone(),
        extra_env,
        snapshot_restore: o.firecracker,
        state_dir: o.state_dir.clone(),
        master_key,
    }) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("vam-e2e run: {e}");
            return 2;
        }
    };
    let spawn_err = vamd.start().err();
    let base = vamd.base_url();
    let ca_path = vamd.ca_path();
    let port = base.rsplit(':').next().unwrap_or("").to_string();
    let mut cfg = Cfg::new(RunTag(tag.clone()));
    let bench_real =
        o.bench.as_ref().is_some_and(|b| b.real) || live_plan.as_ref().is_some_and(|p| !p.mock);
    (cfg.step_budget, cfg.scenario_budget) =
        resolve_budgets(bench_real, o.step_budget, o.scenario_budget);
    let cfg_scenario_budget = cfg.scenario_budget;
    let (step_budget_ms, scenario_budget_ms) = (
        cfg.step_budget.as_millis() as u64,
        cfg.scenario_budget.as_millis() as u64,
    );
    if o.firecracker {
        // The first start bakes the golden snapshot (and, with the lane's soak, N more)
        // before the API comes up.
        cfg.health_timeout = lane_health_timeout(std::env::var("VAM_GOLDEN_BAKE_SOAK").ok());
    }
    let pieces = cat.pieces.iter().map(|(_, w)| w.clone()).collect();
    let mut engine = Engine::new(
        Api::with_ca_path(&base, &key, &tag, ca_path),
        Box::new(vamd),
        cfg,
        pieces,
    );
    if let Some(m) = connector_mocks {
        engine.set_connector_mocks(m);
    }
    engine.set_marketplace_root(marketplace_root);
    engine.set_run_dir(out.clone());
    if let Some(s) = marketplace_server {
        engine.set_marketplace_server(s);
    }
    if let Some(p) = o.bench.as_ref().and_then(|b| b.profile.as_deref()) {
        engine.set_profile(p);
    }
    if let Some((models, _)) = &bench_plan {
        engine.allow_models(models);
        if o.firecracker {
            engine.set_node_mode("vm");
        }
    }
    if let Some(p) = &live_plan {
        engine.allow_models(&p.models());
        // A live entry runs on this lane's node whatever its `needs` says (HH-R143).
        engine.set_node_mode(if o.firecracker { "vm" } else { "process" });
        if let Some(a) = &p.advisor {
            engine.set_advisor_model(a);
        }
    }
    match spawn_err {
        Some(e) => {
            // The engine reports the failed start as class `env` in each scenario.
            engine.set_prepare_error(crate::engine::Fail::new(
                crate::scenario::Class::Env,
                "vamd starts",
                e,
            ));
        }
        None => engine.prepare(),
    }
    // The node-side gates for a real model: guestMode vm and the credential in the node's own
    // secret store. A refusal ends the invocation before any trial (nothing is spent).
    let bench_provider = o
        .bench
        .as_ref()
        .map(|b| b.provider.as_str())
        .or(o.live.as_ref().map(|l| l.provider.as_str()))
        .unwrap_or(crate::bench::PROVIDER_DIRECT);
    if bench_provider == crate::bench::PROVIDER_VERCEL {
        engine.set_model_provider("vercel");
    }
    let gate_models: Option<Vec<String>> = match (&bench_plan, &live_plan) {
        (Some((models, _)), _) => Some(models.clone()),
        (None, Some(p)) if !p.mock => Some(p.models()),
        _ => None,
    };
    if let Some(models) = &gate_models {
        if engine.prepare_failure().is_none() {
            let gate = engine.node_facts().and_then(|(mode, ids)| {
                crate::bench::check_node(
                    mode.as_deref(),
                    &ids,
                    models,
                    &vam_inference::ModelCatalog::new(),
                    bench_provider,
                )
            });
            if let Err(e) = gate {
                engine.vamd.stop();
                eprintln!("vam-e2e run --bench: {e}");
                return 2;
            }
        }
    }

    let started = Instant::now();
    let started_at = format!("{:?}", std::time::SystemTime::now());
    let mut results: Vec<(&Scenario, ScenarioResult, Option<String>)> = Vec::new();
    // One entry per run: each scenario once, or k trials per model under `--bench`. With
    // `--grid`, each trial runs as the control and then once per grid name, so a cap stop leaves
    // whole sets (HH-R97).
    let grid: Vec<crate::grid::GridSwitch> = o
        .bench
        .as_ref()
        .filter(|b| !b.grid.is_empty())
        .and_then(|b| crate::grid::parse(&b.grid, b.profile.as_deref()).ok())
        .unwrap_or_default();
    let work: Vec<GridWork> = match (&o.bench, &bench_plan) {
        (Some(b), Some((models, _))) => grid_work(&run_list, models, b.k, &grid),
        _ => run_list.iter().map(|s| (*s, None, None)).collect(),
    };
    let mut cap = o.bench.as_ref().and_then(|b| b.max_usd_micro);
    let mut reserve = o.bench.as_ref().and_then(|b| b.reserve_micro);
    let mut stop_run = o.bench.as_ref().and_then(|b| b.stop_run_micro);
    if let Some(g) = &guarded {
        // The flags can only make the task's guards stricter.
        cap = Some(cap.map_or(g.left_micro, |c| c.min(g.left_micro)));
        reserve = Some(reserve.map_or(g.bound.run_micro, |r| r.max(g.bound.run_micro)));
        stop_run = Some(stop_run.map_or(g.stop_micro, |s| s.min(g.stop_micro)));
        engine.set_call_bound(Some(g.bound.clone()));
    }
    engine.set_run_stop(stop_run);
    let mut spent: i64 = 0;
    let mut stopped: Option<crate::bench::CapStop> = None;
    let mut trial_models: Vec<Option<String>> = Vec::new();
    let mut trial_ids: Vec<Option<(String, u32)>> = Vec::new();
    let mut trial_variants: Vec<(Option<String>, bool)> = Vec::new();
    for (s, trial, variant) in &work {
        let s: &&Scenario = s;
        if let (Some(cap), Some(reserve), Some(_)) = (cap, reserve, trial) {
            if let Err(stop) = crate::bench::reserve_check(spent, cap, reserve) {
                stopped = Some(stop);
                break;
            }
        }
        let trial_model = trial.as_ref().map(|(m, _)| m.clone());
        trial_models.push(trial_model.clone());
        trial_ids.push(trial.clone());
        // A variant's trials get their own folder, brief and resource names.
        let trial_id = match variant {
            Some(g) => format!("{}--{}", s.id, g.name),
            None => s.id.clone(),
        };
        engine.set_trial(&trial_id, trial.as_ref().map(|(m, n)| (m.as_str(), *n)));
        engine.set_grid(variant.map(|g| (g.path.to_string(), g.value.clone())));
        engine.set_model(
            trial_model
                .as_deref()
                .or(live_plan.as_ref().map(|p| p.model.as_str()))
                .unwrap_or(crate::usage::MOCK_MODEL),
        );
        // A scenario tagged `slow` waits for an image build on the node: minutes, not
        // the usual 120 s. An explicit `--scenario-budget` still wins.
        engine.set_scenario_budget(match o.scenario_budget {
            Some(d) => d,
            None if s.tags.iter().any(|t| t == "slow") => SLOW_BUILD_BUDGET,
            None => cfg_scenario_budget,
        });
        let res = if started.elapsed() > o.budget {
            let mut r = run_scenario_overbudget(s);
            r.report = crate::runner::report(s, &r.outcome);
            r
        } else {
            run_scenario(&mut engine, s)
        };
        println!("{}", crate::report::line(s, &res));
        let brief = if res.report != crate::runner::Report::Pass {
            let live_switch = live_plan.as_ref().and_then(|p| {
                p.entries
                    .iter()
                    .filter(|(_, sc)| sc.is_some())
                    .nth(results.len())
                    .map(|(e, _)| e.switch.clone())
            });
            let rel = match (trial, live_switch) {
                (Some((m, n)), _) => {
                    format!("briefs/{}.md", crate::report::trial_stem(&trial_id, m, *n))
                }
                (None, Some(sw)) => format!("briefs/live-{sw}.md"),
                (None, None) => format!("briefs/{}.md", s.id),
            };
            let _ = std::fs::write(
                out.join(&rel),
                crate::report::brief(s, &res, std::path::Path::new(".")),
            );
            Some(rel)
        } else {
            None
        };
        if let Some((m, n)) = trial {
            let stem = crate::report::trial_stem(&trial_id, m, *n);
            if let Err(e) = crate::report::write_trial(&out, &stem, m, *n, &res) {
                eprintln!("vam-e2e run --bench: trial folder {stem}: {e}");
            }
        }
        // The cap: sum the trial's cost as the rows will, and start no further trial past it.
        if let (Some(cap), Some(_)) = (cap, trial) {
            // A run stopped for an unknown cost has one, whatever was read of it later.
            let c = match engine.cost_stop() {
                Some("cost-missing") => None,
                _ => crate::bench::cap_cost_micro(&res.measure()),
            };
            let unrecorded = engine.unrecorded_micro();
            if unrecorded > 0 {
                eprintln!("vam-e2e run --bench: the run was cut off; {unrecorded} micro-USD are counted for a call that may be billed without a record");
            }
            let c = c.map(|c| c.saturating_add(unrecorded));
            match crate::bench::cap_check(spent, c, cap) {
                Ok(total) => spent = total,
                Err(stop) => {
                    // An unknown cost counts as a whole run.
                    spent = match (c, &guarded) {
                        (None, Some(g)) => spent.saturating_add(g.bound.run_micro),
                        _ => stop.spend_micro,
                    };
                    stopped = Some(stop);
                }
            }
        }
        // The live cap: checked between entries only (HH-R146).
        if let (Some(l), Some(_)) = (&o.live, &live_plan) {
            let c = crate::bench::cap_cost_micro(&res.measure());
            spent = spent.saturating_add(c.unwrap_or(0));
            let more = results.len() + 1 < work.len();
            if let Some(reason) = crate::live::cap_stop(spent, l.max_usd_micro, Some(c)) {
                if reason == "cost-missing" || more {
                    stopped = Some(crate::bench::CapStop {
                        reason,
                        spend_micro: spent,
                    });
                }
            }
        }
        let variant_name = (!grid.is_empty())
            .then(|| variant.map_or(crate::grid::CONTROL, |g| g.name).to_string());
        trial_variants.push((variant_name, engine.grid_pinned()));
        results.push((s, res, brief));
        if stopped.is_some() {
            break;
        }
    }
    engine.vamd.stop();
    if let Some(g) = &guarded {
        println!(
            "vam-e2e run --bench: counted {:.2} USD in this run, {:.2} USD of the task's {:.2} so far; pass the second number as --spent-usd (spent_usd) next time",
            spent as f64 / 1e6,
            g.before_micro.saturating_add(spent) as f64 / 1e6,
            g.total_micro as f64 / 1e6,
        );
    }
    if let Some(stop) = &stopped {
        eprintln!(
            "vam-e2e run {}: stopped at the cost cap ({}): {} micro-USD spent, {} of {} {} run",
            if live_plan.is_some() {
                "--live"
            } else {
                "--bench"
            },
            stop.reason,
            stop.spend_micro,
            results.len(),
            work.len(),
            if live_plan.is_some() {
                "entries"
            } else {
                "trial(s)"
            }
        );
    }

    let exit = if stopped.is_some() {
        3
    } else if live_plan.is_some() {
        // A switch that does not pass live is a finding, not a failed invocation (HH-R148).
        0
    } else if o.bench.is_some() {
        // A trial that does not pass is a measurement. Only a trial the harness could not run
        // (class harness or env) fails the invocation.
        // The free run of a guarded task goes first and has to pass (FA-R430).
        let mock = o.bench.as_ref().is_some_and(|b| b.mock);
        let broken = results.iter().any(|(s, r, _)| {
            let guarded = s.model.as_ref().is_some_and(|m| m.money.is_some());
            (mock && guarded && r.report != crate::runner::Report::Pass) || matches!(
                &r.outcome,
                crate::runner::Outcome::Failed { class, .. }
                    if matches!(class, crate::scenario::Class::Harness | crate::scenario::Class::Env)
            )
        });
        i32::from(broken)
    } else if results.iter().any(|(_, r, _)| r.report.fails_run()) {
        1
    } else {
        0
    };
    let rows: Vec<(&Scenario, &ScenarioResult, Option<String>)> =
        results.iter().map(|(s, r, b)| (*s, r, b.clone())).collect();
    let vamd_json = serde_json::json!({
        "binary": vamd_bin.display().to_string(),
        "port": port,
        "prepared": engine.prepare_failure().is_none(),
    });
    let summary = crate::report::summary(
        &tag,
        &started_at,
        started.elapsed().as_millis(),
        vamd_json,
        &rows,
        &skipped,
        exit,
        trial_ids
            .iter()
            .flatten()
            .all(|(m, _)| m == crate::usage::MOCK_MODEL),
        &trial_ids,
    );
    let _ = std::fs::write(
        out.join("summary.json"),
        serde_json::to_vec_pretty(&summary).unwrap_or_default(),
    );
    if exit == 0 && !o.keep {
        let _ = std::fs::remove_dir_all(out.join("vamd").join("state"));
        let _ = std::fs::remove_dir_all(out.join("vamd").join("home"));
    }
    if let Some((models, version)) = &bench_plan {
        let catalog = vam_inference::ModelCatalog::new();
        let trials: Vec<crate::bench::Trial> = results
            .iter()
            .zip(&trial_models)
            .zip(&trial_variants)
            .filter_map(|(((s, r, _), model), (variant, pinned))| {
                let m = s.model.as_ref()?;
                Some(crate::bench::Trial {
                    task: m.task.clone(),
                    model: model.clone().unwrap_or_else(|| models[0].clone()),
                    mode: "on".into(),
                    pass: r.report == crate::runner::Report::Pass,
                    timed_out: r.timed_out,
                    route: m.route.clone(),
                    measure: r.measure(),
                    variant: variant.clone(),
                    grid_pinned: *pinned,
                })
            })
            .collect();
        let k = o.bench.as_ref().and_then(|b| b.k).unwrap_or_else(|| {
            run_list
                .iter()
                .filter_map(|s| s.model.as_ref().map(|m| m.k))
                .max()
                .unwrap_or(1)
        });
        let res = crate::bench::results(
            &trials,
            &crate::bench::ResultsInput {
                task_set_version: version,
                k: u64::from(k),
                provenance: crate::bench::Provenance {
                    mock: models.iter().all(|m| m == crate::usage::MOCK_MODEL),
                    ..Default::default()
                },
                run_tag: &tag,
                step_budget_ms,
                scenario_budget_ms,
                asked: crate::bench::asked_harness(
                    o.bench.as_ref().and_then(|b| b.profile.as_deref()),
                ),
                asked_variants: grid
                    .iter()
                    .filter_map(|g| {
                        let p = o.bench.as_ref().and_then(|b| b.profile.as_deref());
                        Some((g.name.to_string(), crate::grid::asked(p, g)?))
                    })
                    .collect(),
            },
            &catalog,
        );
        let mut res = res;
        if let (Some(stop), Some(cap)) = (&stopped, cap) {
            res["stoppedAt"] = serde_json::json!(stop.reason);
            res["maxUsd"] = serde_json::json!(cap as f64 / 1_000_000.0);
            res["spendMicro"] = serde_json::json!(stop.spend_micro);
        }
        match crate::bench::write_results(&res, &out, std::path::Path::new(".")) {
            Ok(files) => files.iter().for_each(|f| println!("wrote {}", f.display())),
            Err(e) => eprintln!("vam-e2e run --bench: results: {e}"),
        }
    }
    if let (Some(p), Some(l)) = (&live_plan, &o.live) {
        let rows = live_rows(p, &results, &out, &[key.as_str()]);
        let header = crate::live::Header {
            version: l.version.clone(),
            model: p.model.clone(),
            advisor_model: p.advisor.clone(),
            provider: bench_provider.to_string(),
            mock: p.mock,
            max_usd_micro: l.max_usd_micro,
            spend_micro: spent,
            stopped_at: stopped.as_ref().map(|s| s.reason),
            run_tag: tag.clone(),
        };
        let json = crate::live::results_json(&header, &rows);
        let wrote = std::fs::write(
            out.join("live-results.json"),
            serde_json::to_vec_pretty(&json).unwrap_or_default(),
        )
        .and_then(|_| {
            std::fs::write(
                out.join("live-report.md"),
                crate::live::report_md(&header, &rows),
            )
        });
        match wrote {
            Ok(()) => println!(
                "wrote {} and {}",
                out.join("live-results.json").display(),
                out.join("live-report.md").display()
            ),
            Err(e) => eprintln!("vam-e2e run --live: report: {e}"),
        }
        for r in &rows {
            println!("live {:<16} {}", r.switch, r.result.as_str());
        }
    }
    let t = &summary["totals"];
    println!(
        "{} scenario(s): {} pass, {} fail, {} red (right reason), {} red (wrong reason), {} skipped. Output: {}",
        results.len(), t["pass"], t["fail"], t["redRightReason"], t["redWrongReason"], t["skipped"], out.display()
    );
    exit
}

/// One run of the work list: the scenario, its bench trial (model, n) and its grid variant.
type GridWork<'a, 'g> = (
    &'a Scenario,
    Option<(String, u32)>,
    Option<&'g crate::grid::GridSwitch>,
);

/// The bench work list: per scenario, model and trial, the control and then each grid variant.
fn grid_work<'a, 'g>(
    run_list: &[&'a Scenario],
    models: &[String],
    k_flag: Option<u32>,
    grid: &'g [crate::grid::GridSwitch],
) -> Vec<GridWork<'a, 'g>> {
    let mut out = Vec::new();
    for s in run_list {
        let k = k_flag.or(s.model.as_ref().map(|m| m.k)).unwrap_or(1).max(1);
        for m in models {
            for n in 1..=k {
                out.push((*s, Some((m.clone(), n)), None));
                for g in grid {
                    out.push((*s, Some((m.clone(), n)), Some(g)));
                }
            }
        }
    }
    out
}

/// The live report rows, in list order: each run entry's result, with its recording written to
/// `<out>/recorded/<switch>.json`; skipped and not-run entries after them (HH-R145, R147).
fn live_rows(
    p: &LivePlan,
    results: &[(&Scenario, ScenarioResult, Option<String>)],
    out: &std::path::Path,
    keys: &[&str],
) -> Vec<crate::live::Row> {
    use crate::live::{LiveResult, Row};
    let _ = std::fs::create_dir_all(out.join("recorded"));
    let mut ran = results.iter();
    let mut rows = Vec::new();
    for (e, sc) in &p.entries {
        let base = Row {
            switch: e.switch.clone(),
            scenario: e.scenario.clone(),
            result: LiveResult::NotRun,
            reason: String::new(),
            tokens: 0,
            cost_micro: None,
            run_ids: Vec::new(),
            redactions: 0,
        };
        if sc.is_none() {
            rows.push(Row {
                result: LiveResult::Skipped,
                reason: "needs --advisor-model".into(),
                ..base
            });
            continue;
        }
        let Some((_, r, _)) = ran.next() else {
            rows.push(base);
            continue;
        };
        let m = r.measure();
        let ev = &r.evidence;
        let receipt = ev.extras.last().and_then(|x| x.receipt.as_ref());
        let (result, reason) = crate::live::classify(
            r.report == crate::runner::Report::Pass,
            &live_failure(r),
            m.usage.calls,
            receipt,
            &e.evidence,
        );
        let threads: Vec<(String, Option<&serde_json::Value>)> = ev
            .runs
            .iter()
            .zip(&ev.extras)
            .map(|(run, x)| {
                let k = if run.workspace_id.is_empty() || run.thread_id.is_empty() {
                    String::new()
                } else {
                    format!("{}/{}", run.workspace_id, run.thread_id)
                };
                (k, x.thread.as_ref())
            })
            .collect();
        let (rec, redactions) = crate::live::recording(&e.switch, &e.scenario, &threads, keys);
        let _ = std::fs::write(
            out.join("recorded").join(format!("{}.json", e.switch)),
            serde_json::to_vec_pretty(&rec).unwrap_or_default(),
        );
        rows.push(Row {
            result,
            // A failure text can quote a request; the keys never reach the report (HH-R147).
            reason: crate::live::redact(&reason, keys).0,
            tokens: m.tokens(),
            cost_micro: crate::bench::cap_cost_micro(&m),
            run_ids: ev.runs.iter().map(|r| r.run_id.clone()).collect(),
            redactions,
            ..base
        });
    }
    rows
}

fn run_scenario_overbudget(s: &Scenario) -> ScenarioResult {
    use crate::runner::{Outcome, Report};
    ScenarioResult {
        outcome: Outcome::Failed {
            position: "when.0".into(),
            class: crate::scenario::Class::Harness,
        },
        report: Report::Fail,
        timed_out: false,
        expected: "the invocation budget has time left".into(),
        observed: format!("invocation budget used up before `{}` started", s.id),
        duration_ms: 0,
        evidence: crate::driver::Evidence {
            runs: vec![],
            refusal: None,
            vamd_log: String::new(),
            guest_logs: vec![],
            extras: vec![],
            ledger: vec![],
        },
    }
}

/// Step and scenario budgets in force. Mock, smoke and CI keep 30 s / 120 s; a real model under
/// `--bench` gets 180 s / 10 min (each trial is its own scenario run, so the scenario budget is
/// per trial). A flag overrides either default on any run.
pub fn resolve_budgets(
    bench_real: bool,
    step: Option<Duration>,
    scenario: Option<Duration>,
) -> (Duration, Duration) {
    let (s, sc) = if bench_real {
        (Duration::from_secs(180), Duration::from_secs(600))
    } else {
        (Duration::from_secs(30), Duration::from_secs(120))
    };
    (step.unwrap_or(s), scenario.unwrap_or(sc))
}

/// The scenario budget of a scenario tagged `slow`.
const SLOW_BUILD_BUDGET: Duration = Duration::from_secs(20 * 60);

pub fn parse_budget(s: &str) -> Result<Duration, String> {
    parse_duration(s).ok_or_else(|| format!("bad duration `{s}` (use 300ms, 45s or 10m)"))
}

#[cfg(test)]
mod tests {
    /// FA-R430: a paid run of a task with a total needs what was spent before, and gets the rest.
    #[test]
    fn a_guarded_task_needs_what_was_spent_before() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../e2e/scenarios");
        let text = std::fs::read_to_string(dir.join("a-model-builds-a-crm-from-one-message.yaml"))
            .unwrap();
        let s: crate::scenario::Scenario = serde_yaml::from_str(&text).unwrap();
        let models = ["anthropic/claude-sonnet-5.6".to_string()];
        assert!(super::money_guard(&[&s], &models, None).is_err());
        let g = super::money_guard(&[&s], &models, Some(1_200_000))
            .unwrap()
            .expect("guarded");
        assert_eq!((g.stop_micro, g.bound.run_micro), (900_000, 1_000_000));
        assert_eq!((g.left_micro, g.bound.output_tokens), (1_800_000, 8_000));
        let spent = super::money_guard(&[&s], &models, Some(4_000_000));
        assert_eq!(spent.unwrap().expect("guarded").left_micro, 0);
        assert!(super::money_guard(&[], &models, None).unwrap().is_none());
    }

    fn slice_ok() -> SliceFlags {
        SliceFlags {
            bench: true,
            slice: Some("bfcl".into()),
            firecracker: true,
            mock: true,
            ..Default::default()
        }
    }

    #[test]
    fn the_parts_of_a_selection_hold_every_scenario_once() {
        let mut seen = Vec::new();
        for i in 1..=4 {
            let part: Part = format!("{i}/4").parse().unwrap();
            let held = part.of_list((0..10).collect());
            assert!((2..=3).contains(&held.len()), "{held:?}");
            seen.extend(held);
        }
        seen.sort_unstable();
        assert_eq!(seen, (0..10).collect::<Vec<_>>());
        for bad in ["0/4", "5/4", "1/0", "1", "a/4", "1/4/2"] {
            assert!(bad.parse::<Part>().is_err(), "{bad}");
        }
    }

    #[test]
    fn slice_flags_are_checked() {
        let ok = slice_flags(&slice_ok()).unwrap();
        assert_eq!(
            (ok.cases, ok.mock, ok.model.as_str()),
            (None, true, crate::usage::MOCK_MODEL)
        );
        let real = slice_flags(&SliceFlags {
            mock: false,
            real: true,
            models: vec!["anthropic/claude-haiku-5.5".into()],
            cases: Some("100".into()),
            ..slice_ok()
        })
        .unwrap();
        assert_eq!(real.cases, Some(100));
        let edge = slice_flags(&SliceFlags {
            cases: Some("200".into()),
            ..slice_ok()
        })
        .unwrap();
        assert_eq!(edge.cases, Some(200));
        assert_eq!(real.model, "anthropic/claude-haiku-5.5");
        let refused: Vec<(SliceFlags, &str)> = vec![
            (
                SliceFlags {
                    scenarios: true,
                    ..slice_ok()
                },
                "--scenarios",
            ),
            (
                SliceFlags {
                    grid: true,
                    ..slice_ok()
                },
                "--grid",
            ),
            (
                SliceFlags {
                    k: true,
                    ..slice_ok()
                },
                "-k",
            ),
            (
                SliceFlags {
                    task_set_version: true,
                    ..slice_ok()
                },
                "--task-set-version",
            ),
            (
                SliceFlags {
                    recorded: true,
                    ..slice_ok()
                },
                "--recorded",
            ),
            (
                SliceFlags {
                    slice: Some("tau2".into()),
                    ..slice_ok()
                },
                "unknown slice",
            ),
            (
                SliceFlags {
                    cases: Some("0".into()),
                    ..slice_ok()
                },
                "--cases",
            ),
            (
                SliceFlags {
                    cases: Some("201".into()),
                    ..slice_ok()
                },
                "--cases",
            ),
            (
                SliceFlags {
                    cases: Some("ten".into()),
                    ..slice_ok()
                },
                "--cases",
            ),
            (
                SliceFlags {
                    firecracker: false,
                    ..slice_ok()
                },
                "--firecracker",
            ),
            (
                SliceFlags {
                    bench: false,
                    ..slice_ok()
                },
                "--bench",
            ),
            (
                SliceFlags {
                    mock: false,
                    ..slice_ok()
                },
                "--mock",
            ),
            (
                SliceFlags {
                    mock: false,
                    real: true,
                    ..slice_ok()
                },
                "--model",
            ),
            (
                SliceFlags {
                    slice: None,
                    cases: Some("5".into()),
                    ..slice_ok()
                },
                "--slice",
            ),
        ];
        for (f, word) in refused {
            let e = slice_flags(&f).unwrap_err();
            assert!(e.contains(word), "{f:?}: {e}");
            assert!(!e.contains('\n'), "one line: {e}");
        }
    }

    #[test]
    fn no_slice_keeps_today() {
        // Today's flag sets never reach the slice check: it runs only with --slice or --cases.
        let today = BenchOpts {
            mock: true,
            k: Some(2),
            grid: vec!["judge".into()],
            provider: crate::bench::PROVIDER_DIRECT.into(),
            ..Default::default()
        };
        assert!(bench_models(&today, true).is_ok());
        assert!(grid_work(&[&bench_scenario()], &["m".to_string()], Some(2), &[]).len() == 2);
        // A slice run's exit codes stay apart from today's 0, 1, 2 and 3.
        assert_eq!(crate::bench_slice::EXIT_FAULTS, 4);
    }
    use super::*;

    fn bench_scenario() -> Scenario {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../e2e/scenarios/bench-agent-stops-a-repeating-failure.yaml");
        serde_yaml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn grid_runs_control_then_one_variant_per_name() {
        let s = bench_scenario();
        let grid = crate::grid::parse(&["loop-detect".into(), "judge".into()], None).unwrap();
        let work = grid_work(&[&s], &["m".to_string()], Some(2), &grid);
        let got: Vec<(u32, &str)> = work
            .iter()
            .map(|(_, t, v)| (t.as_ref().unwrap().1, v.map_or("control", |g| g.name)))
            .collect();
        assert_eq!(
            got,
            [
                (1, "control"),
                (1, "loop-detect"),
                (1, "judge"),
                (2, "control"),
                (2, "loop-detect"),
                (2, "judge")
            ]
        );
        // No grid: one entry per trial, as before.
        assert_eq!(grid_work(&[&s], &["m".to_string()], Some(2), &[]).len(), 2);
    }

    #[test]
    fn grid_cost_cap_covers_every_variant() {
        // Synthetic priced trials of 10 micro-USD under a 35 micro-USD cap: the run stops after
        // the fourth trial, whatever its variant, and no variant ran without its control.
        let s = bench_scenario();
        let grid = crate::grid::parse(&["loop-detect".into(), "judge".into()], None).unwrap();
        let work = grid_work(&[&s], &["m".to_string()], Some(2), &grid);
        let (mut spent, mut ran) = (0i64, Vec::new());
        for w in &work {
            ran.push(w);
            match crate::bench::cap_check(spent, Some(10), 35) {
                Ok(t) => spent = t,
                Err(stop) => {
                    assert_eq!(stop.reason, "max-usd");
                    break;
                }
            }
        }
        assert_eq!(ran.len(), 4);
        for (i, (_, t, v)) in ran.iter().enumerate() {
            if v.is_some() {
                assert!(ran[..i].iter().any(|(_, ct, cv)| cv.is_none() && ct == t));
            }
        }
    }

    #[test]
    fn budget_defaults_and_overrides() {
        let (s, sc) = (Duration::from_secs, Duration::from_secs);
        assert_eq!(resolve_budgets(false, None, None), (s(30), sc(120)));
        assert_eq!(resolve_budgets(true, None, None), (s(180), sc(600)));
        assert_eq!(resolve_budgets(false, Some(s(5)), None), (s(5), sc(120)));
        assert_eq!(
            resolve_budgets(true, Some(s(60)), Some(sc(300))),
            (s(60), sc(300))
        );
    }

    #[test]
    fn os_random_hex_is_long_hex_and_differs() {
        let (a, b) = (os_random_hex(32).unwrap(), os_random_hex(32).unwrap());
        assert_ne!(a, b);
        for k in [&a, &b] {
            assert_eq!(k.len(), 64);
            assert!(k
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        }
    }

    #[test]
    fn the_persistent_admin_key_is_private_prefixed_and_random() {
        use std::os::unix::fs::PermissionsExt;
        let t = std::env::temp_dir().join(format!("vam-e2e-nodekey-{}", rand_hex(8)));
        let a = persistent_node(&Some(t.join("a")), |_| Some("cd".repeat(32)))
            .unwrap()
            .unwrap()
            .0;
        let b = persistent_node(&Some(t.join("b")), |_| Some("cd".repeat(32)))
            .unwrap()
            .unwrap()
            .0;
        assert_ne!(a, b);
        let hex = a.strip_prefix("vam_sk_e2e_").expect("prefix");
        assert_eq!(hex.len(), 64);
        assert!(hex.chars().all(|c| c.is_ascii_hexdigit()));
        let mode = std::fs::metadata(t.join("a/node-key"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn lane_diag_env_is_forwarded_only_when_set() {
        assert!(lane_diag_env_from(|_| None).is_empty());
        assert!(lane_diag_env_from(|_| Some(String::new())).is_empty());
        let got = lane_diag_env_from(|k| (k == "VAM_SERIAL_CONSOLE").then(|| "1".to_string()));
        assert_eq!(
            got,
            vec![("VAM_SERIAL_CONSOLE".to_string(), "1".to_string())]
        );
        let all = lane_diag_env_from(|k| k.starts_with("VAM_").then(|| "1".to_string()));
        assert_eq!(all.len(), 4);
        for k in ["VAM_TIMING", "VAM_GOLDEN_BAKE_SOAK"] {
            assert!(all.iter().any(|(n, _)| n == k), "{k} must be forwarded");
        }
        // Nothing else leaks through.
        assert!(lane_diag_env_from(|k| (k == "HOME").then(|| "/x".to_string())).is_empty());
    }

    #[test]
    fn lane_health_timeout_grows_with_the_soak() {
        assert_eq!(lane_health_timeout(None), Duration::from_secs(90));
        assert_eq!(
            lane_health_timeout(Some("x".into())),
            Duration::from_secs(90)
        );
        assert_eq!(
            lane_health_timeout(Some("5".into())),
            Duration::from_secs(240)
        );
    }

    #[test]
    fn the_microvm_lane_needs_root_for_the_jailer() {
        assert_eq!(
            euid_from_status("Name:\tx\nUid:\t1001\t0\t1001\t1001\n"),
            Some(0)
        );
        assert_eq!(
            euid_from_status("Uid:\t1001\t1001\t1001\t1001\n"),
            Some(1001)
        );
        assert_eq!(euid_from_status("Name:\tx\n"), None);
        assert!(require_root_for_jailer(Some(0)).is_ok());
        let e = require_root_for_jailer(Some(1001)).unwrap_err();
        assert!(
            e.contains("needs root") && e.contains("sudo") && e.contains("class env"),
            "{e}"
        );
        assert!(require_root_for_jailer(None).is_err());
    }

    #[test]
    fn lane_assets_need_all_four_files() {
        let t = std::env::temp_dir().join(format!("vam-e2e-assets-{}", rand_hex(8)));
        std::fs::create_dir_all(&t).unwrap();
        let f = t.join("x");
        std::fs::write(&f, "x").unwrap();
        let p = f.display().to_string();
        let env = |missing: &'static str| {
            let p = p.clone();
            move |k: &str| {
                if k == missing {
                    None
                } else {
                    Some(p.clone())
                }
            }
        };
        let ok = lane_assets_from(env("")).unwrap();
        assert_eq!(ok.len(), 4);
        let twin = lane_assets_from(|k| {
            (k == "VAM_FIRECRACKER_BIN"
                || k.starts_with("VAM_") && !k.contains("BIN")
                || k == "VAMD_JAILER_BIN")
                .then(|| p.clone())
        })
        .unwrap();
        assert_eq!(twin[0].0, "VAMD_FIRECRACKER_BIN");
        assert!(lane_assets_from(env("VAM_KERNEL_PATH"))
            .unwrap_err()
            .contains("VAM_KERNEL_PATH"));
        assert!(lane_assets_from(|_| Some("/nonexistent/x".into()))
            .unwrap_err()
            .contains("not a file"));
        let _ = std::fs::remove_dir_all(t);
    }

    #[test]
    fn package_mirrors_value_percent_encodes_the_path() {
        let plain = package_mirrors_value(std::path::Path::new("/repo/mirror")).expect("value");
        assert_eq!(
            plain,
            "pypi=file:///repo/mirror/pypi/simple/,npm=file:///repo/mirror/npm/"
        );
        // A repo path with %, #, ? and a comma stays one valid value: the comma is %2C.
        let odd =
            package_mirrors_value(std::path::Path::new("/r/a,b%c#d?e f/mirror")).expect("value");
        assert_eq!(
            odd.matches(',').count(),
            1,
            "only the separator is a raw comma: {odd}"
        );
        for raw in ["%2C", "%25", "%23", "%3F"] {
            assert!(odd.contains(raw), "{raw} in {odd}");
        }
        assert!(!odd.contains('#') && !odd.contains('?') && !odd.contains(' '));
    }
}

#[cfg(test)]
mod named_tests {
    use super::*;

    fn catalog() -> Catalog {
        let one = |id: &str, needs: &str, only_named: bool, model: &str| {
            let text = format!(
                "id: {id}\ntitle: t\ntags: [chat]\nneeds: {needs}\nwhen: [{{approve: latest}}]\nstatus: active\nonlyNamed: {only_named}\n{model}"
            );
            (PathBuf::new(), serde_yaml::from_str(&text).unwrap())
        };
        Catalog {
            scenarios: vec![
                one("process", "process", false, ""),
                one("vm", "firecracker", false, ""),
                one("speed", "process", true, ""),
                one(
                    "task",
                    "process",
                    true,
                    "model: {task: t, version: '0.9.0'}\n",
                ),
            ],
            ..Default::default()
        }
    }

    fn opts(scenarios: &[&str], all: bool, smoke: bool, firecracker: bool) -> RunOpts {
        RunOpts {
            root: PathBuf::new(),
            scenarios: scenarios.iter().map(|s| s.to_string()).collect(),
            tags: Vec::new(),
            all,
            smoke,
            part: None,
            firecracker,
            budget: Duration::from_secs(1),
            step_budget: None,
            scenario_budget: None,
            out: None,
            bin_dir: None,
            keep: false,
            state_dir: None,
            bench: None,
            live: None,
        }
    }

    fn ids(c: &Catalog, o: RunOpts) -> Vec<String> {
        select(c, &o)
            .unwrap()
            .iter()
            .map(|s| s.id.clone())
            .collect()
    }

    #[test]
    fn only_named_scenarios_stay_out_of_every_set() {
        let c = catalog();
        assert_eq!(ids(&c, opts(&[], true, false, false)), ["process", "vm"]);
        assert_eq!(ids(&c, opts(&[], false, true, false)), ["process"]);
        assert_eq!(ids(&c, opts(&[], false, false, true)), ["vm"]);
        let mut tagged = opts(&[], false, false, false);
        tagged.tags = vec!["chat".into()];
        assert_eq!(ids(&c, tagged), ["process", "vm"]);
    }

    #[test]
    fn named_scenarios_run_alone_and_on_either_lane() {
        let c = catalog();
        assert_eq!(ids(&c, opts(&["speed"], false, false, true)), ["speed"]);
        assert_eq!(
            ids(&c, opts(&["vm", "speed"], false, false, true)),
            ["vm", "speed"]
        );
        let speed = &c.scenarios[2].1;
        assert!(lane_ok(speed, true, false, false) && lane_ok(speed, false, false, false));
        assert!(!lane_ok(&c.scenarios[0].1, true, false, false));
    }

    #[test]
    fn a_bench_run_takes_an_only_named_task_by_name_alone() {
        let c = catalog();
        assert!(select_bench(&c, &opts(&[], false, false, false)).is_err());
        let named = select_bench(&c, &opts(&["task"], false, false, false)).unwrap();
        assert_eq!(named[0].id, "task");
    }
}
