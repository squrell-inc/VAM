//! The engine: arranges world pieces and executes steps against a vamd over HTTP.

use crate::api::{seg, Api, ConnError, Reply};
use crate::events::bare;
use crate::runner::{piece_name, Arranged, RunTag, StepExecutor, StepOutcome, World};
use crate::scenario::{
    Chat, Class, DecideGate, DecideOpts, Needs, Scenario, Step, ThreadMode, ThreadSel,
};
use crate::vamd::Vamd;
use crate::world::{PieceKind, WorldPiece};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const MOCK_MODEL: &str = "mock-model";

/// The node's money limit per run when no operator set one (5 USD).
const DEFAULT_RUN_COST_LIMIT_MICRO: i64 = 5_000_000;

/// `{{advisorModel}}` when the live check names no advisor: a catalog model the mock serves.
pub const DEFAULT_ADVISOR_MODEL: &str = "claude-sonnet-5-5";

#[derive(Debug, Clone)]
pub struct Cfg {
    pub tag: RunTag,
    pub step_budget: Duration,
    pub scenario_budget: Duration,
    /// How long after a run is terminal an expectation may still become true.
    pub settle: Duration,
    pub health_timeout: Duration,
    pub poll: Duration,
}

impl Cfg {
    pub fn new(tag: RunTag) -> Cfg {
        Cfg {
            tag,
            step_budget: Duration::from_secs(30),
            scenario_budget: Duration::from_secs(120),
            settle: Duration::from_secs(5),
            health_timeout: Duration::from_secs(30),
            poll: Duration::from_millis(100),
        }
    }
}

/// `15s`, `2m`, `300ms`.
pub fn parse_duration(s: &str) -> Option<Duration> {
    let s = s.trim();
    let (num, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit())?);
    let n: u64 = num.parse().ok()?;
    match unit {
        "ms" => Some(Duration::from_millis(n)),
        "s" => Some(Duration::from_secs(n)),
        "m" => Some(Duration::from_secs(n * 60)),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail {
    pub class: Class,
    pub expected: String,
    pub observed: String,
}

impl Fail {
    pub fn new(class: Class, expected: impl Into<String>, observed: impl Into<String>) -> Fail {
        Fail {
            class,
            expected: expected.into(),
            observed: observed.into(),
        }
    }
}

fn conn(e: ConnError) -> Fail {
    Fail::new(
        Class::Env,
        "vamd answers",
        format!("connection failed: {}", e.0),
    )
}

pub fn is_terminal(state: &str) -> bool {
    matches!(
        state,
        "RUN_STATE_SUCCEEDED"
            | "RUN_STATE_FAILED"
            | "RUN_STATE_CANCELLED"
            | "RUN_STATE_TIMED_OUT"
            | "RUN_STATE_EXPIRED"
            | "RUN_STATE_REJECTED"
    )
}

/// A key that never prints: `Debug` hides it, and nothing writes it to a brief or summary.
#[derive(Clone)]
struct Secret(String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

/// `n` random bytes as hex: the OS source, else a per-process random hasher seeded with the clock.
fn secret_hex(n: usize) -> String {
    use std::io::Read;
    let mut buf = vec![0u8; n];
    let from_os = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .is_ok();
    if !from_os {
        use std::hash::{BuildHasher, Hasher};
        for chunk in buf.chunks_mut(8) {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0),
            );
            let v = h.finish().to_le_bytes();
            chunk.copy_from_slice(&v[..chunk.len()]);
        }
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// The suffix of trial `n` (from 1) on `model`: `k<n><4 hex of the scenario id and model name>`. Short, because it
/// lands in resource names that vamd limits.
pub fn trial_suffix(scenario: &str, model: &str, n: u32) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    scenario.hash(&mut h);
    model.hash(&mut h);
    format!("k{n}{:04x}", h.finish() as u16)
}

/// Whether a scenario's mock script has the agent call `page_publish`.
fn mock_publishes_pages(s: &Scenario) -> bool {
    s.mock.iter().any(|rule| {
        serde_yaml::to_string(rule)
            .map(|text| text.contains("page_publish"))
            .unwrap_or(false)
    })
}

/// The user name of a created identity: `name` when vamd accepts it (at most 64 characters),
/// else the alias cut short with a hash of the full name and the run tag.
fn identity_name(name: &str, alias: &str, tag: &str) -> String {
    if name.len() <= 64 {
        return name.to_string();
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut h);
    let hash = format!("{:08x}", h.finish() as u32);
    let room = 64usize.saturating_sub(hash.len() + tag.len() + 2);
    let prefix: String = alias.chars().take(room).collect();
    format!("{prefix}-{hash}-{tag}")
}

#[derive(Debug, Clone)]
struct PieceRec {
    kind: PieceKind,
    /// The world piece this alias names.
    piece: String,
    urn: String,
    /// The run-unique name the piece was made under (`{{name:<piece>}}`).
    name: String,
}

#[derive(Debug, Clone, Default)]
pub struct RunRec {
    pub agent: String,
    /// Alias of the `org` piece the run was started as, when given.
    pub identity: Option<String>,
    pub run_id: String,
    pub session_id: String,
    pub workspace_id: String,
    /// The thread's label as the node reports it (`threadRef`).
    pub thread_ref: String,
    /// The Space and thread ids the node reports; follow-ups and thread reads use them.
    pub space_id: String,
    pub thread_id: String,
    /// The run was started as an App key in an App Space (`chat` with `app`).
    pub app_run: bool,
    /// The agent resource the run was started on.
    pub agent_urn: String,
    pub state: String,
    pub steps: Vec<Value>,
    pub error: String,
    pub events: Vec<Value>,
    cursor: i64,
    terminal_at: Option<Instant>,
}

#[derive(Debug, Default)]
struct Ctx {
    /// The trial's run was stopped for its cost, and when the stop was last sent.
    cost_stop: Option<&'static str>,
    stop_sent: Option<Instant>,
    /// Unix seconds when the scenario began: a grant made after it is the scenario's own, even
    /// when it points at a Space no run of the scenario ran in (a NEW workspace).
    started_unix: i64,
    pieces: HashMap<String, PieceRec>,
    order: Vec<String>,
    runs: Vec<RunRec>,
    /// The scenario's `mock:` rules, in order (an App run's tool-result reads match them).
    mock_rules: Vec<Value>,
    last_refusal: Option<String>,
    /// The HTTP status of that refusal, when the step knows it.
    last_refusal_status: Option<u16>,
    /// The URN a `put-draft` or an inline `chat` step wrote or tried, by (piece alias, identity
    /// alias or `bootstrap`).
    drafts: HashMap<(String, String), String>,
    /// `defaultNamespace` per identity alias (or `bootstrap`), for `{{ns}}`.
    namespaces: HashMap<String, String>,
    /// A wait ended on the step or scenario budget (not on the product failing).
    budget_timeout: bool,
    threads: u32,
    /// The id of the scenario being run: `{tag}` is unique to it and the run.
    scenario_id: String,
    /// Keys of the identities that `org` pieces created, by piece alias.
    identities: HashMap<String, Secret>,
    /// Username, user id, passwords and sessions of those identities (`identity.rs`).
    accounts: HashMap<String, identity::Account>,
    /// Values of `secret` pieces, by alias. Never printed.
    secrets: HashMap<String, Secret>,
    /// Ids of the org MCP connections that `mcp-connection` pieces made; removed at cleanup.
    mcp_connections: Vec<String>,
    /// What the latest `flood` step saw.
    flood: Option<FloodSeen>,
    /// Test brokers and the latest fire (`triggers.rs`).
    trig: triggers::TrigState,
    /// The schedule broker's gateway socket (`schedule.rs`).
    sched: schedule::SchedState,
    /// Connector steps and mock providers (`connectors.rs`).
    conn: connectors::ConnState,
    /// The recovery keys and what was set up for copies of app data (`copies.rs`).
    copies: copies::CopiesState,
    /// The machine beside the node (`restoring.rs`).
    other: restoring::Other,
    /// The scratch tree the latest `cli` step ran on (`root: { same: true }` reuses it).
    cli_root: Option<std::path::PathBuf>,
    /// The secret a `cli` step captured (`{{secret}}` in later `cli` steps). Never printed.
    cli_secret: Option<String>,
    /// Words a `cli` step kept with `remember` (`{{<as>}}` in later `cli` checks).
    cli_vars: HashMap<String, String>,
    /// Apps that `app` pieces made, by piece alias (`identity.rs`). The key never prints.
    apps: HashMap<String, identity::AppRec>,
    /// Running `release-server` pieces by alias (`cli.rs`).
    release_servers: HashMap<String, crate::release_server::ReleaseServer>,
    /// Broker ids a `cli` step may have registered; deleted at cleanup (`cli.rs`).
    cli_brokers: Vec<String>,
    /// Marketplace steps (`marketplace.rs`).
    mkt: marketplace::MktState,
    /// Open `stream-open` connections by name (`stream.rs`); dropped with the scenario.
    streams: HashMap<String, stream::Handle>,
    /// Held `voice-live` connections by name (`voice_live.rs`); dropped with the scenario.
    voice_lives: HashMap<String, voice_live::Live>,
}

type Check = Box<dyn Fn(&mut Engine) -> Result<Probe, Fail>>;

fn probe(met: bool) -> Probe {
    if met {
        Probe::Met
    } else {
        Probe::Pending
    }
}

enum Probe {
    Met,
    Pending,
    Impossible(String),
}

enum WaitEnd {
    Fail(Fail),
    Timeout { scenario_budget: bool },
    Impossible(String),
}

#[path = "channels.rs"]
pub mod channels;
#[path = "cleanup.rs"]
pub mod cleanup;
#[path = "cli.rs"]
pub mod cli;
#[path = "connectors.rs"]
pub mod connectors;
#[path = "copies.rs"]
pub mod copies;
#[path = "delegation.rs"]
pub mod delegation;
#[path = "effects.rs"]
pub mod effects;
#[path = "fixes.rs"]
pub mod fixes;
#[path = "identity.rs"]
pub mod identity;
#[path = "marketplace.rs"]
pub mod marketplace;
#[path = "node_script.rs"]
pub mod node_script;
#[path = "notifications.rs"]
pub mod notifications;
#[path = "outcomes.rs"]
pub mod outcomes;
#[path = "restoring.rs"]
pub mod restoring;
#[path = "schedule.rs"]
pub mod schedule;
#[path = "steer.rs"]
pub mod steer;
#[path = "stream.rs"]
pub mod stream;
#[path = "triggers.rs"]
pub mod triggers;
#[path = "voice_live.rs"]
pub mod voice_live;

pub struct Engine {
    key_seq: u32,
    pub api: Api,
    pub vamd: Box<dyn Vamd>,
    pub cfg: Cfg,
    pieces: HashMap<String, WorldPiece>,
    ctx: Ctx,
    deadline: Instant,
    prepare_error: Option<Fail>,
    node_mode: Option<Option<String>>,
    /// The model each run is pinned to (`inputs.model`). `mock-model` unless a bench trial sets one.
    model: String,
    /// The harness profile every chat names (`inputs.harness.profile`); none means `base`.
    profile: Option<String>,
    /// A `--grid` variant's one switch change (dotted switch, value), added to every chat's
    /// harness unless the chat sets that switch itself (HH-R97).
    grid: Option<(String, Value)>,
    /// A chat of this scenario set the grid's switch itself, so its value won.
    grid_pinned: bool,
    /// `--stop-run-usd` in micro-USD: a run that costs this much is stopped.
    run_stop_micro: Option<i64>,
    /// With a guarded task: the dearest one call can be.
    call_bound: Option<crate::bench::CallBound>,
    /// Real models the node allows besides `mock-model` (a bench selection).
    extra_models: Vec<String>,
    /// What `{{advisorModel}}` becomes in pieces and `set-node` steps (HH-R144): the live check's
    /// `--advisor-model` on a real run, else `claude-sonnet-5-5`, which the mock serves.
    advisor_model: String,
    /// A `set-node` step changed the node's model settings; the next scenario restores them.
    node_models_touched: bool,
    /// A step changed the node's money limit per run; the next scenario puts 5 USD back.
    node_limit_touched: bool,
    /// A step wrote the node's default assistant (`/v1/node/primary-agent`, `vam node pa`); the
    /// teardown clears it with the bootstrap key.
    node_primary_touched: bool,
    /// A step wrote a model record (`/v1/node/models/<id>`, `vam node models`); the teardown
    /// removes the operator's records, which puts a built-in it overrode back.
    node_records_touched: bool,
    /// A step wrote `/v1/node/theme` or a font under it; the teardown puts the default theme
    /// back and deletes the uploaded fonts.
    node_theme_touched: bool,
    /// The scenario's mock script publishes a page (`page_publish`); the teardown deletes the
    /// pages its identities own, so they do not outlive it (the bootstrap key's list is shared).
    pages_published: bool,
    /// A step wrote `/v1/node/sharing`; the teardown puts org sharing back on.
    node_sharing_touched: bool,
    /// A step wrote `/v1/node/voice`; the teardown turns voice off and clears its models.
    node_voice_touched: bool,
    /// A scenario named a default gateway; the next scenario puts `vercel` back.
    node_gateway_touched: bool,
    /// The node's document reader was set; the reset clears it with the models.
    node_reader_touched: bool,
    /// The `nodeEnv` the running vamd was started with; a scenario with another one restarts it.
    node_env_applied: std::collections::BTreeMap<String, String>,
    /// The run's `--out` folder: `node-script` steps get it as `VAM_OUT`.
    run_dir: Option<std::path::PathBuf>,
    /// The folders under the node's `suspend/` when the scenario started; the suspend steps look
    /// only at folders made since.
    suspend_baseline: Vec<std::path::PathBuf>,
    /// The `model_provider` input a bench run sends (`vercel` routes through the AI Gateway).
    model_provider: Option<String>,
    /// The guest mode every scenario needs, in place of its own `needs` (a bench on the vm node).
    mode_override: Option<&'static str>,
    /// Bench trial identity appended to the run tag: empty for every non-bench run.
    trial_suffix: String,
    next_trial: Option<String>,
    /// The runner-hosted mock providers, when the run needs them.
    connector_mocks: Option<std::sync::Arc<connectors::Mocks>>,
    /// Where marketplace pieces make their repositories.
    marketplace_root: Option<std::path::PathBuf>,
    /// Serves the marketplace pieces that need a key.
    marketplace_server: Option<crate::git_server::GitServer>,
    /// A bench slice run (BB2): chat text goes out as written, with no expansion and no
    /// whitespace change (`crate::bench_slice::slice_prompt`).
    verbatim_chat: bool,
}

/// The step id vamd gives an app-page outside action's attempt (`outside_action_confirm.rs`).
const OUTSIDE_ACTION_STEP: &str = "outside-action";

impl Engine {
    pub fn new(api: Api, vamd: Box<dyn Vamd>, cfg: Cfg, pieces: Vec<WorldPiece>) -> Engine {
        Engine {
            api,
            vamd,
            deadline: Instant::now() + cfg.scenario_budget,
            cfg,
            pieces: pieces.into_iter().map(|p| (p.piece.clone(), p)).collect(),
            ctx: Ctx::default(),
            key_seq: 0,
            prepare_error: None,
            node_mode: None,
            model: MOCK_MODEL.to_string(),
            profile: None,
            grid: None,
            grid_pinned: false,
            extra_models: Vec::new(),
            advisor_model: DEFAULT_ADVISOR_MODEL.to_string(),
            node_models_touched: false,
            node_limit_touched: false,
            node_primary_touched: false,
            node_records_touched: false,
            node_theme_touched: false,
            pages_published: false,
            node_sharing_touched: false,
            node_voice_touched: false,
            node_gateway_touched: false,
            node_reader_touched: false,
            node_env_applied: std::collections::BTreeMap::new(),
            run_dir: None,
            suspend_baseline: Vec::new(),
            model_provider: None,
            mode_override: None,
            trial_suffix: String::new(),
            next_trial: None,
            connector_mocks: None,
            marketplace_root: None,
            marketplace_server: None,
            verbatim_chat: false,
            run_stop_micro: None,
            call_bound: None,
        }
    }

    /// Stops a run through the node once its trial's calls cost this much (`--stop-run-usd`).
    pub fn set_run_stop(&mut self, limit_micro: Option<i64>) {
        self.run_stop_micro = limit_micro;
    }

    /// Also stops a run while two more calls could still pass what one run may cost.
    pub fn set_call_bound(&mut self, bound: Option<crate::bench::CallBound>) {
        self.call_bound = bound;
    }

    /// What the last trial may have been billed that no record shows: one uncached call, when a
    /// run of it did not end by itself. 0 without a bound.
    pub fn unrecorded_micro(&self) -> i64 {
        let cut = self
            .ctx
            .runs
            .iter()
            .any(|r| r.state != "RUN_STATE_SUCCEEDED");
        match &self.call_bound {
            Some(b) if cut => b.next_call_micro(&self.run_inputs(), true),
            _ => 0,
        }
    }

    fn run_inputs(&self) -> Vec<crate::usage::RunInput<'_>> {
        self.ctx
            .runs
            .iter()
            .map(|r| crate::usage::RunInput {
                events: &r.events,
                ..Default::default()
            })
            .collect()
    }

    /// Why the last trial's run was stopped for its cost (`stop-run-usd` or `cost-missing`).
    pub fn cost_stop(&self) -> Option<&'static str> {
        self.ctx.cost_stop
    }

    /// Chat text is sent as written (a bench slice run, BB2).
    pub fn set_verbatim_chat(&mut self, on: bool) {
        self.verbatim_chat = on;
    }

    /// The mock providers `mock-provider` pieces use (started by the runner before vamd).
    pub fn set_connector_mocks(&mut self, m: std::sync::Arc<connectors::Mocks>) {
        self.connector_mocks = Some(m);
    }

    /// Real models the node should allow (call before `prepare`).
    pub fn allow_models(&mut self, models: &[String]) {
        self.extra_models = models
            .iter()
            .filter(|m| m.as_str() != MOCK_MODEL)
            .cloned()
            .collect();
    }

    /// Every scenario runs on a node of this guest mode (`"vm"`), whatever its `needs` says.
    pub fn set_node_mode(&mut self, mode: &'static str) {
        self.mode_override = Some(mode);
    }

    /// Sends `inputs.model_provider` with real-model runs (the mock never gets it).
    pub fn set_model_provider(&mut self, provider: &str) {
        self.model_provider = Some(provider.to_string());
    }

    /// Names this harness profile in every run's `inputs.harness`.
    pub fn set_profile(&mut self, profile: &str) {
        self.profile = Some(profile.to_string());
    }

    /// Adds this grid change (dotted switch, value) to every chat's harness from the next
    /// scenario on; `None` runs the control.
    pub fn set_grid(&mut self, grid: Option<(String, Value)>) {
        self.grid = grid;
    }

    /// Did a chat of the last scenario set the grid's switch itself (its own value won)?
    pub fn grid_pinned(&self) -> bool {
        self.grid_pinned
    }

    /// What `{{advisorModel}}` becomes (HH-R144).
    pub fn set_advisor_model(&mut self, model: &str) {
        self.advisor_model = model.to_string();
    }

    /// `{{model}}` (the pinned model) and `{{advisorModel}}` in a `set-node` model id.
    fn model_vars(&self, id: &str) -> String {
        id.replace("{{model}}", &self.model)
            .replace("{{advisorModel}}", &self.advisor_model)
    }

    /// Pins the following runs to this model.
    pub fn set_model(&mut self, model: &str) {
        self.model = model.to_string();
    }

    /// What the node says about itself, for the bench gates: `guestMode` and the binding ids in
    /// its org secret store (metadata only; no value is read).
    pub fn node_facts(&mut self) -> Result<(Option<String>, Vec<String>), String> {
        let node = self.api.get("/v1/node").map_err(|e| e.0)?;
        if !node.ok() {
            return Err(format!("GET /v1/node answered {}", node.status));
        }
        let mode = node.json()["status"]["guestMode"]
            .as_str()
            .map(String::from);
        let secrets = self.api.get("/v1/secrets?scope=org").map_err(|e| e.0)?;
        if !secrets.ok() {
            return Err(format!(
                "GET /v1/secrets?scope=org answered {} (the runner's key must be allowed to list secrets)",
                secrets.status
            ));
        }
        let ids = secrets.json()["secrets"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|m| m["bindingId"].as_str().or(m["binding_id"].as_str()))
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();
        Ok((mode, ids))
    }

    /// Starts nothing: waits for health and allows the mock model. A failure is kept and reported
    /// as class `env` at the first step of every scenario.
    pub fn prepare(&mut self) {
        self.prepare_error = self.prepare_inner().err();
    }

    fn prepare_inner(&mut self) -> Result<(), Fail> {
        self.wait_healthy()?;
        self.put_node_models(&self.base_models(), None, None, false, false)
    }

    /// The models the runner allows on the node: the mock model and any real ones it was given.
    fn base_models(&self) -> Vec<String> {
        let mut allowed = vec![MOCK_MODEL.to_string()];
        allowed.extend(self.extra_models.iter().cloned());
        allowed
    }

    /// `PUT /v1/node/allowed-models`; `default` is sent only when set (`""` clears it).
    /// `clear_reader` also clears the document reader, which the shorter base list would drop.
    /// `reset_limit` puts the money limit per run back to its default. Send it only after a node
    /// accepted the field: a node that does not know it refuses the whole request.
    fn put_node_models(
        &self,
        models: &[String],
        default: Option<&str>,
        gateway: Option<&str>,
        clear_reader: bool,
        reset_limit: bool,
    ) -> Result<(), Fail> {
        let mut body = json!({ "models": models });
        if let Some(d) = default {
            body["defaultModel"] = json!(d);
        }
        if clear_reader {
            body["documentReaderModel"] = json!("");
        }
        if let Some(g) = gateway {
            body["defaultGateway"] = json!(g);
        }
        if reset_limit {
            body["runCostLimitMicro"] = json!(DEFAULT_RUN_COST_LIMIT_MICRO);
        }
        let r = self
            .api
            .put("/v1/node/allowed-models", &body)
            .map_err(conn)?;
        if !r.ok() {
            return Err(Fail::new(
                Class::Env,
                "mock model allowed on the node",
                format!("PUT /v1/node/allowed-models -> {} {}", r.status, r.body),
            ));
        }
        Ok(())
    }

    fn set_node(&mut self, n: &crate::scenario::SetNode) -> Result<(), Fail> {
        let models: Vec<String> = n
            .allowed_models
            .iter()
            .map(|m| self.model_vars(m))
            .collect();
        let mut body = json!({
            "models": models,
            "defaultModel": n.default_model.as_deref().map(|m| self.model_vars(m)).unwrap_or_default(),
        });
        if let Some(g) = &n.default_gateway {
            body["defaultGateway"] = json!(g);
        }
        if let Some(reader) = &n.document_reader_model {
            body["documentReaderModel"] = json!(reader);
        }
        let r = self
            .api
            .put("/v1/node/allowed-models", &body)
            .map_err(conn)?;
        if r.ok() {
            self.node_models_touched = true;
            self.node_gateway_touched |= n.default_gateway.is_some();
            self.node_reader_touched |= n
                .document_reader_model
                .as_deref()
                .is_some_and(|m| !m.is_empty());
            return Ok(());
        }
        Err(Fail::new(
            Class::Product,
            "the node takes its model settings",
            format!("PUT /v1/node/allowed-models -> {} {}", r.status, r.body),
        ))
    }

    pub fn wait_healthy(&mut self) -> Result<(), Fail> {
        let start = Instant::now();
        loop {
            if self.api.healthy() {
                return Ok(());
            }
            if !self.vamd.alive() {
                return Err(Fail::new(
                    Class::Env,
                    "vamd healthy",
                    format!("vamd exited. Log tail:\n{}", self.vamd.log_tail(15)),
                ));
            }
            if start.elapsed() > self.cfg.health_timeout {
                return Err(Fail::new(
                    Class::Env,
                    "vamd healthy",
                    format!("no healthy answer in {:?}", self.cfg.health_timeout),
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Resets per-scenario state and starts the scenario clock.
    /// Names the next scenario run as bench trial `n` of a model, or as a plain run (`None`).
    /// Call before `run_scenario`, which then starts the scenario.
    pub fn set_trial(&mut self, scenario: &str, t: Option<(&str, u32)>) {
        self.next_trial = t.map(|(m, n)| trial_suffix(scenario, m, n));
    }

    pub fn begin(&mut self) {
        self.trial_suffix = self.next_trial.take().unwrap_or_default();
        self.begin_inner();
    }

    /// The run tag with the trial suffix: the tag itself outside a bench.
    fn eff_tag(&self) -> RunTag {
        if self.trial_suffix.is_empty() {
            self.cfg.tag.clone()
        } else {
            RunTag(format!("{}-{}", self.cfg.tag.0, self.trial_suffix))
        }
    }

    /// The name of thread `n` of this scenario.
    fn thread_name(&self, n: u32) -> String {
        if self.trial_suffix.is_empty() {
            format!("t{n}")
        } else {
            format!("t{n}-{}", self.trial_suffix)
        }
    }

    fn begin_inner(&mut self) {
        self.grid_pinned = false;
        if self.node_models_touched {
            // A failure here shows at the scenario's first step as an env failure.
            let gateway = self.node_gateway_touched.then_some("vercel");
            self.prepare_error = self
                .put_node_models(
                    &self.base_models(),
                    Some(""),
                    gateway,
                    self.node_reader_touched,
                    self.node_limit_touched,
                )
                .err();
            self.node_models_touched = false;
            self.node_limit_touched = false;
            self.node_reader_touched = false;
            self.node_gateway_touched = false;
        }
        self.ctx = Ctx {
            started_unix: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64),
            ..Ctx::default()
        };
        self.deadline = Instant::now() + self.cfg.scenario_budget;
    }

    /// Sets the run's `--out` folder.
    pub fn set_run_dir(&mut self, dir: std::path::PathBuf) {
        self.run_dir = Some(dir);
    }

    /// Gives the next scenario this budget instead of the configured one (an image build takes
    /// minutes, far over the usual 120 s). Call before `begin`.
    pub fn set_scenario_budget(&mut self, d: Duration) {
        self.cfg.scenario_budget = d;
    }

    pub fn set_prepare_error(&mut self, f: Fail) {
        self.prepare_error = Some(f);
    }

    pub fn prepare_failure(&self) -> Option<&Fail> {
        self.prepare_error.as_ref()
    }

    /// Runs of the current scenario, for `brief.md`.
    pub fn runs(&self) -> &[RunRec] {
        &self.ctx.runs
    }

    /// True when a step or the scenario ran out of its budget.
    pub fn budget_timed_out(&self) -> bool {
        self.ctx.budget_timeout
    }

    pub fn last_refusal(&self) -> Option<&str> {
        self.ctx.last_refusal.as_deref()
    }

    // ---- world -------------------------------------------------------------------------------

    fn apply_piece(&mut self, scenario: &Scenario, piece: &str, alias: &str) -> Result<(), Fail> {
        if self.ctx.pieces.contains_key(alias) {
            return Ok(());
        }
        let wp = self.pieces.get(piece).cloned().ok_or_else(|| {
            Fail::new(
                Class::Scenario,
                format!("world piece `{piece}`"),
                "unknown piece",
            )
        })?;
        for req in &wp.requires {
            self.apply_piece(scenario, req, req)?;
        }
        // A skill's name is the id the model passes to `load_skill`, which a mock script spells
        // out, so it carries no run tag (vamd is throwaway; the scenario id keeps it unique).
        let name = if wp.kind == PieceKind::Skill {
            format!("{alias}-{}", scenario.id)
        } else {
            piece_name(alias, &scenario.id, &self.eff_tag())
        };
        let mut urn = String::new();
        // `copies: n` on an agent piece makes `n` agents named `<name>-1` to `<name>-<n>`; the
        // piece's URN is the first copy's. Without it, one agent under `<name>`.
        let made: Vec<String> = match (wp.kind, wp.copies) {
            (PieceKind::Agent, Some(n)) => (1..=n).map(|i| format!("{name}-{i}")).collect(),
            _ => vec![name.clone()],
        };
        for (copy, made_name) in made.iter().enumerate() {
            if let Some(body) = &wp.body {
                let text = self.subst(body.to_string(), made_name);
                let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                let copy_urn = body
                    .pointer("/spec/resourceId/urn")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if copy == 0 {
                    urn = copy_urn.clone();
                }
                let urn = copy_urn;
                let coll = match wp.kind {
                    PieceKind::Agent => "agents",
                    PieceKind::Playbook => "playbooks",
                    PieceKind::Org
                    | PieceKind::Secret
                    | PieceKind::McpConnection
                    | PieceKind::Skill
                    | PieceKind::Broker
                    | PieceKind::WorkspaceSeed
                    | PieceKind::MockProvider
                    | PieceKind::GitMarketplace
                    | PieceKind::ReleaseServer
                    | PieceKind::App => "",
                };
                // A deferred playbook, or a deferred agent that is not released, is written by a
                // `put-draft` step, as an identity.
                let skip_put = wp.written_by_step();
                if !coll.is_empty() && !skip_put {
                    let r = self.api.put(&format!("/v1/{coll}"), &body).map_err(conn)?;
                    if !r.ok() {
                        return Err(Fail::new(
                            Class::Harness,
                            format!("PUT /v1/{coll} for piece `{piece}`"),
                            format!("{} {}", r.status, r.body),
                        ));
                    }
                    if wp.release && !wp.deferred {
                        let r = self
                            .api
                            .post(
                                &format!("/v1/{coll}/{}/release", seg(&urn)),
                                &json!({ "version": { "major": 1, "minor": 0, "patch": 0 } }),
                            )
                            .map_err(conn)?;
                        if !r.ok() {
                            return Err(Fail::new(
                                Class::Harness,
                                format!("release of piece `{piece}`"),
                                format!("{} {}", r.status, r.body),
                            ));
                        }
                    }
                }
            }
        }
        if wp.kind == PieceKind::Org {
            self.make_identity(
                alias,
                wp.role.as_deref().unwrap_or("Owner"),
                wp.scopes.as_deref(),
                &name,
                wp.username.as_deref(),
            )?;
        }
        if wp.kind == PieceKind::Secret {
            self.put_secret_piece(alias, &name, &wp)?;
        }
        if wp.kind == PieceKind::McpConnection {
            self.put_mcp_connection_piece(alias, &wp, &name)?;
        }
        if wp.kind == PieceKind::Skill && !wp.deferred {
            self.publish_skill_piece(&wp, &name, &urn)?;
        }
        if wp.kind == PieceKind::Broker {
            self.start_broker_piece(&wp, &name)?;
        }
        if wp.kind == PieceKind::WorkspaceSeed {
            self.seed_workspace_piece(&wp)?;
        }
        if wp.kind == PieceKind::MockProvider {
            self.start_mock_provider_piece(alias, &wp)?;
        }
        if wp.kind == PieceKind::GitMarketplace {
            self.start_git_marketplace_piece(alias, &wp)?;
        }
        if wp.kind == PieceKind::ReleaseServer {
            self.start_release_server_piece(alias, &wp)?;
        }
        if wp.kind == PieceKind::App {
            self.make_app_piece(scenario, alias, &wp, &name)?;
        }
        self.ctx.pieces.insert(
            alias.to_string(),
            PieceRec {
                kind: wp.kind,
                piece: piece.to_string(),
                urn,
                name,
            },
        );
        self.ctx.order.push(alias.to_string());
        Ok(())
    }

    /// An `org` piece with a role other than Owner is a second identity: a user with a random
    /// password and one minted key. The bootstrap key stays the Owner.
    fn make_identity(
        &mut self,
        alias: &str,
        role: &str,
        scopes: Option<&[String]>,
        name: &str,
        template: Option<&str>,
    ) -> Result<(), Fail> {
        let norm: String = role
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        let wire = match norm.as_str() {
            "owner" | "operator" => return Ok(()),
            "member" => "member",
            "publisher" => "publisher",
            "orgadmin" => "org_admin",
            other => {
                return Err(Fail::new(
                    Class::Scenario,
                    "an org role of Owner, Member, Publisher or OrgAdmin",
                    format!("role `{other}` of org piece `{alias}`"),
                ))
            }
        };
        let username = match template {
            Some(t) => t.replace("{tag}", &identity::unique_token(&[alias, name])),
            None => identity_name(name, alias, &self.eff_tag().0),
        };
        let password = secret_hex(24);
        let r = self
            .api
            .post(
                "/v1/users",
                &json!({ "username": username, "password": password, "role": wire }),
            )
            .map_err(conn)?;
        if !r.ok() {
            // A piece that names its own login name tests what the node accepts: a refusal is
            // the product's answer, not a broken harness.
            let class = if template.is_some() {
                Class::Product
            } else {
                Class::Harness
            };
            return Err(Fail::new(
                class,
                format!("POST /v1/users for org piece `{alias}` creates the user"),
                format!("{} {}", r.status, r.body),
            ));
        }
        let user_id = r.json()["user"]["userId"]
            .as_str()
            .filter(|u| !u.is_empty())
            .ok_or_else(|| {
                Fail::new(
                    Class::Product,
                    format!(
                        "POST /v1/users for org piece `{alias}` answers the new user's `userId`"
                    ),
                    format!("{} without a userId", r.status),
                )
            })?
            .to_string();
        let mut key_body = json!({ "name": "e2e" });
        if let Some(list) = scopes {
            key_body["scopes"] = json!(list);
        }
        let r = self
            .api
            .post(&format!("/v1/users/{}/keys", seg(&user_id)), &key_body)
            .map_err(conn)?;
        // The success body carries the secret: it is never printed.
        let secret = r.json()["secret"].as_str().unwrap_or_default().to_string();
        if !r.ok() || secret.is_empty() {
            return Err(Fail::new(
                Class::Harness,
                format!("POST /v1/users/<id>/keys for org piece `{alias}`"),
                if r.ok() {
                    "200 without a secret".to_string()
                } else {
                    format!("{} {}", r.status, r.body)
                },
            ));
        }
        self.ctx
            .identities
            .insert(alias.to_string(), Secret(secret));
        self.ctx.accounts.insert(
            alias.to_string(),
            identity::Account {
                username,
                user_id,
                current: Secret(password),
                previous: None,
                session: None,
                previous_session: None,
            },
        );
        Ok(())
    }

    /// The key to act as: `None` is the bootstrap key. `alias` must name an `org` piece.
    pub(super) fn key_of(&self, alias: Option<&str>) -> Result<Option<String>, Fail> {
        let Some(a) = alias else { return Ok(None) };
        match self.ctx.pieces.get(a) {
            Some(p) if p.kind == PieceKind::Org => {
                Ok(self.ctx.identities.get(a).map(|s| s.0.clone()))
            }
            // An `app` piece: its App key.
            Some(p) if p.kind == PieceKind::App && self.ctx.apps.contains_key(a) => {
                Ok(self.ctx.apps.get(a).map(|r| r.secret.0.clone()))
            }
            _ => Err(Fail::new(
                Class::Scenario,
                format!("org alias `{a}`"),
                "not an org piece in `given`",
            )),
        }
    }

    /// The key a run acts as, for its own reads and its decisions.
    fn run_key(&self, i: usize) -> Option<String> {
        let alias = self.ctx.runs[i].identity.as_deref()?;
        // A run an App key started belongs to the App's owner, who reads and decides it.
        if let Some(app) = self.ctx.apps.get(alias) {
            return app.owner_key.clone();
        }
        self.ctx.identities.get(alias).map(|s| s.0.clone())
    }

    fn arrange_inner(&mut self, s: &Scenario) -> Result<Arranged, Fail> {
        self.pages_published = mock_publishes_pages(s);
        if self.prepare_error.is_some() {
            return Ok(Arranged::default());
        }
        self.apply_node_env(s)?;
        self.suspend_baseline = self
            .vamd
            .state_dir()
            .map(|d| effects::snapshot_folders(&d.join("drive9").join("suspend")))
            .unwrap_or_default();
        for g in &s.given {
            self.apply_piece(s, g.piece(), g.alias())?;
        }
        Ok(Arranged {
            names: self.ctx.order.clone(),
        })
    }

    /// Clears the node default assistant a scenario set, before its marketplace goes (the default
    /// may name an installed agent). A missing route (404/405) is fine: nothing was set.
    fn cleanup_node_primary(&mut self) {
        if std::mem::take(&mut self.node_primary_touched) {
            match self
                .api
                .put("/v1/node/primary-agent", &json!({ "agentUrn": "" }))
            {
                Ok(r) if r.ok() || matches!(r.status, 404 | 405) => {}
                Ok(r) => eprintln!(
                    "vam-e2e: cleanup: the node default assistant could not be cleared ({} {})",
                    r.status,
                    self.scrub(&r.body.chars().take(200).collect::<String>())
                ),
                Err(_) => eprintln!(
                    "vam-e2e: cleanup: the node default assistant could not be cleared (no answer)"
                ),
            }
        }
    }

    /// Puts org sharing back on (bootstrap key) so a switch a scenario turned off does not outlive
    /// it. A missing route (404 or 405) is ignored: the node has no sharing setting yet.
    fn cleanup_node_sharing(&mut self) {
        if !std::mem::take(&mut self.node_sharing_touched) {
            return;
        }
        match self
            .api
            .put("/v1/node/sharing", &json!({ "orgSharing": true }))
        {
            Ok(r) if r.ok() || matches!(r.status, 404 | 405) => {}
            Ok(r) => eprintln!(
                "vam-e2e: cleanup: node org sharing could not be switched back on ({} {})",
                r.status,
                self.scrub(&r.body.chars().take(200).collect::<String>())
            ),
            Err(_) => {
                eprintln!(
                    "vam-e2e: cleanup: node org sharing could not be switched back on (no answer)"
                )
            }
        }
    }

    /// Puts the VAM default theme back (bootstrap key) and deletes the uploaded fonts, so a theme
    /// or font a scenario wrote does not outlive it. The theme goes first: a font a theme token
    /// names cannot be deleted. A 404 or 405 (route missing) is ignored.
    fn cleanup_node_theme(&mut self) {
        if !std::mem::take(&mut self.node_theme_touched) {
            return;
        }
        let default = json!({
            "tokens": {
                "brand": "#1F6FEB", "brandText": "#FFFFFF", "surface": "#FFFFFF",
                "surfaceAlt": "#F6F7F9", "text": "#1A1D21", "muted": "#5B6470",
                "border": "#E3E6EA", "success": "#1A7F37", "warning": "#9A6700",
                "danger": "#CF222E", "info": "#0969DA", "fontBody": "Hanken Grotesk",
                "fontHeading": "Hanken Grotesk", "fontMono": "IBM Plex Mono",
                "radius": "8px", "spaceS": "8px", "spaceM": "16px", "spaceL": "32px"
            },
            "locked": [],
            // Left out, the node keeps the rules (full-apps FA-R201).
            "appRules": ""
        });
        match self.api.put("/v1/node/theme", &default) {
            Ok(r) if r.ok() || matches!(r.status, 404 | 405) => {}
            Ok(r) => eprintln!(
                "vam-e2e: cleanup: the node theme could not be reset ({} {})",
                r.status,
                self.scrub(&r.body.chars().take(200).collect::<String>())
            ),
            Err(_) => eprintln!("vam-e2e: cleanup: the node theme could not be reset (no answer)"),
        }
        let Ok(list) = self.api.get("/v1/node/theme/fonts") else {
            return;
        };
        let Ok(v) = serde_json::from_str::<Value>(&list.body) else {
            return;
        };
        for f in v["fonts"].as_array().into_iter().flatten() {
            if let Some(name) = f["name"].as_str() {
                let _ = self
                    .api
                    .delete(&format!("/v1/node/theme/fonts/{}", seg(name)));
            }
        }
    }

    /// Deletes the pages the scenario's identities own (the bootstrap key's and each `org`
    /// piece's), so a page a run published does not outlive the scenario: the bootstrap key is
    /// shared by every scenario of a run and `GET /v1/pages` lists the owner's own. This also
    /// covers a scenario that ends red before its own steps could delete. Best effort, like the
    /// other node cleanups; a missing route (404/405) or a refused delete is skipped.
    fn cleanup_pages(&mut self) {
        if !std::mem::take(&mut self.pages_published) {
            return;
        }
        let mut keys: Vec<Option<String>> = vec![None];
        keys.extend(self.ctx.identities.values().map(|k| Some(k.0.clone())));
        for key in keys {
            // A page that cannot be deleted stays in the list: stop when a pass deletes none.
            for _ in 0..20 {
                let Ok(list) = self.api.get_as(key.as_deref(), "/v1/pages?size=100") else {
                    break;
                };
                if !list.ok() {
                    break;
                }
                let v = list.json();
                let mut deleted = 0;
                for p in v["pages"].as_array().into_iter().flatten() {
                    if let Some(id) = p["pageId"].as_str() {
                        if let Ok(r) = self
                            .api
                            .delete_as(key.as_deref(), &format!("/v1/pages/{}", seg(id)))
                        {
                            if r.ok() {
                                deleted += 1;
                            }
                        }
                    }
                }
                if deleted == 0 {
                    break;
                }
            }
        }
    }

    /// Removes the operator's model records a scenario wrote, so a record it disabled does not
    /// outlive it. Best effort, like the default assistant.
    fn cleanup_node_records(&mut self) {
        if !std::mem::take(&mut self.node_records_touched) {
            return;
        }
        let Ok(list) = self.api.get("/v1/models") else {
            return;
        };
        let Ok(v) = serde_json::from_str::<Value>(&list.body) else {
            return;
        };
        for r in v["models"].as_array().into_iter().flatten() {
            if r["source"] == "operator" {
                if let Some(id) = r["id"].as_str() {
                    let _ = self.api.delete(&format!("/v1/node/models/{id}"));
                }
            }
        }
    }

    /// Puts the voice setting back to never set. Best effort, like the default assistant.
    fn cleanup_node_voice(&mut self) {
        if std::mem::take(&mut self.node_voice_touched) {
            let off =
                json!({ "enabled": false, "hearModel": "", "hearAs": "recording", "fixModel": "" });
            let _ = self.api.put("/v1/node/voice", &off);
        }
    }

    /// Where a `process-guest` node looks for the test-only load failure
    /// (`vam-orchestrator`, `stage_context`).
    fn thread_context_marker(&self) -> Option<std::path::PathBuf> {
        self.vamd
            .state_dir()
            .map(|d| d.join("drive9").join(".e2e-fail-thread-context"))
    }

    fn thread_context(&mut self, fail: bool) -> Result<(), Fail> {
        let env = |e: String| Fail::new(Class::Env, "the node's thread-context marker", e);
        let path = self
            .thread_context_marker()
            .ok_or_else(|| env("the runner does not own the node's state dir".into()))?;
        set_marker(&path, fail).map_err(|e| env(format!("{}: {e}", path.display())))
    }

    /// Cancels the scenario's runs and ends their sessions. Catalog entries stay: their names are
    /// run-unique and the vamd is throwaway.
    fn cleanup_inner(&mut self) {
        // The first machine is the one that the rest cleans up.
        self.cleanup_other_machine();
        // First: the node is shared, so the next scenario must load its threads again.
        if let Some(path) = self.thread_context_marker() {
            if let Err(e) = set_marker(&path, false) {
                eprintln!("vam-e2e: cleanup: {} stays: {e}", path.display());
            }
        }
        let runs = self.ctx.runs.clone();
        self.revoke_app_keys();
        self.stop_brokers();
        self.cleanup_cli();
        // Connectors first: an installed connector's node state (its client and vault secret) can only
        // be cleared while the connector is installed, and removing its marketplace uninstalls it.
        self.cleanup_connectors();
        self.cleanup_node_primary();
        self.cleanup_node_voice();
        self.cleanup_node_records();
        self.cleanup_node_theme();
        self.cleanup_copies();
        self.cleanup_pages();
        self.cleanup_node_sharing();
        self.cleanup_marketplaces();
        // The connection's credentials and host must not reach a later scenario's session.
        for id in std::mem::take(&mut self.ctx.mcp_connections) {
            let _ = self
                .api
                .delete(&format!("/v1/mcp/connections/{}?scope=org", seg(&id)));
        }
        // Runs vamd started on its own (a delegated child the scenario never followed) end too.
        self.cleanup_unseen_runs();
        for (i, r) in runs.into_iter().enumerate() {
            // As the run's own identity: a member's run is not the bootstrap key's to cancel.
            let key = self.run_key(i);
            if !is_terminal(&r.state) {
                let _ = self.api.post_as(
                    key.as_deref(),
                    &format!("/v1/runs/{}/cancel", seg(&r.run_id)),
                    &json!({}),
                );
            }
            if !r.session_id.is_empty() {
                let _ = self.api.post_as(
                    key.as_deref(),
                    &format!("/v1/sessions/{}/terminate", seg(&r.session_id)),
                    &json!({}),
                );
            }
        }
    }

    // ---- polling -----------------------------------------------------------------------------

    fn refresh(&mut self, i: usize) -> Result<(), Fail> {
        let run_id = self.ctx.runs[i].run_id.clone();
        let key = self.run_key(i);
        let r = self
            .api
            .get_as(key.as_deref(), &format!("/v1/runs/{}", seg(&run_id)))
            .map_err(conn)?;
        if !r.ok() {
            return Err(Fail::new(
                Class::Harness,
                "run status readable",
                format!("GET run -> {} {}", r.status, r.body),
            ));
        }
        let v = r.json();
        let st = &v["status"];
        let rec = &mut self.ctx.runs[i];
        rec.state = st["state"].as_str().unwrap_or_default().to_string();
        rec.steps = st["stepStatuses"].as_array().cloned().unwrap_or_default();
        rec.error = st["error"].to_string();
        if let Some(s) = st["sessionId"].as_str().filter(|s| !s.is_empty()) {
            rec.session_id = s.to_string();
        }
        if is_terminal(&rec.state) {
            rec.terminal_at.get_or_insert_with(Instant::now);
        } else {
            rec.terminal_at = None;
        }
        let cursor = rec.cursor;
        let r = self
            .api
            .get_as(
                key.as_deref(),
                &format!("/v1/runs/{}/events?after={cursor}", seg(&run_id)),
            )
            .map_err(conn)?;
        if !r.ok() && self.run_stop_micro.is_some() {
            // Without the events the cost can't be watched: the trial ends, which cancels it.
            self.ctx.cost_stop = Some("cost-missing");
            self.stop_run(i);
            return Err(Fail::new(
                Class::Harness,
                "run events readable",
                format!("GET run events -> {} {}", r.status, r.body),
            ));
        }
        if r.ok() {
            let v = r.json();
            let rec = &mut self.ctx.runs[i];
            for e in v["events"].as_array().cloned().unwrap_or_default() {
                if let Some(seq) = e["sequence"]
                    .as_i64()
                    .or_else(|| e["sequence"].as_str().and_then(|x| x.parse().ok()))
                {
                    rec.cursor = rec.cursor.max(seq);
                }
                rec.events.push(e);
            }
        }
        self.watch_cost(i);
        Ok(())
    }

    /// `--stop-run-usd`: adds up the trial's calls as the rows will and stops run `i` past the
    /// limit. Every read of the run's events comes through here, far more often than every 10 s;
    /// the stop itself is sent again only after 10 s.
    fn watch_cost(&mut self, i: usize) {
        let Some(limit) = self.run_stop_micro else {
            return;
        };
        if is_terminal(&self.ctx.runs[i].state) {
            return;
        }
        let bound = self.call_bound.as_ref();
        let Some(reason) = crate::bench::run_stop_reason(&self.run_inputs(), limit, bound) else {
            return;
        };
        self.ctx.cost_stop = Some(reason);
        if self
            .ctx
            .stop_sent
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
        {
            eprintln!("vam-e2e run: stopping the run ({reason})");
            self.stop_run(i);
        }
    }

    /// `POST /v1/runs/{id}/stop`. A stop the node is slow to answer goes on without the caller.
    fn stop_run(&mut self, i: usize) {
        self.ctx.stop_sent = Some(Instant::now());
        let key = self.run_key(i);
        let path = format!("/v1/runs/{}/stop", seg(&self.ctx.runs[i].run_id));
        match self.api.post_as(key.as_deref(), &path, &json!({})) {
            Ok(r) if r.ok() => {}
            Ok(r) => eprintln!("vam-e2e run: stop -> {} {}", r.status, r.body),
            Err(_) => eprintln!("vam-e2e run: the node did not answer the stop yet"),
        }
    }

    fn wait_for(
        &mut self,
        budget: Duration,
        watch: Option<usize>,
        mut probe: impl FnMut(&mut Engine) -> Result<Probe, Fail>,
    ) -> Result<(), WaitEnd> {
        let start = Instant::now();
        let mut poll = self.cfg.poll;
        loop {
            if let Some(i) = watch {
                self.refresh(i).map_err(WaitEnd::Fail)?;
            }
            match probe(self).map_err(WaitEnd::Fail)? {
                Probe::Met => return Ok(()),
                Probe::Impossible(m) => return Err(WaitEnd::Impossible(m)),
                Probe::Pending => {}
            }
            if let Some(i) = watch {
                if let Some(t) = self.ctx.runs[i].terminal_at {
                    if t.elapsed() >= self.cfg.settle {
                        let r = &self.ctx.runs[i];
                        return Err(WaitEnd::Impossible(format!(
                            "run ended {} (error {})",
                            r.state, r.error
                        )));
                    }
                }
            }
            let scenario_over = Instant::now() >= self.deadline;
            if scenario_over || start.elapsed() >= budget {
                return Err(WaitEnd::Timeout {
                    scenario_budget: scenario_over,
                });
            }
            std::thread::sleep(poll);
            if start.elapsed() > Duration::from_secs(2) {
                poll = poll.max(Duration::from_millis(250));
            }
        }
    }

    /// Turns a wait that did not succeed into a failure with the right class.
    fn wait_fail(&mut self, e: WaitEnd, what: &str, watch: Option<usize>) -> Fail {
        match e {
            WaitEnd::Fail(f) => f,
            WaitEnd::Timeout { scenario_budget } => {
                self.ctx.budget_timeout = true;
                let mut observed = match watch {
                    Some(i) => format!(
                        "run still {} when the {} ran out",
                        self.ctx.runs[i].state,
                        if scenario_budget {
                            "scenario budget"
                        } else {
                            "step budget"
                        }
                    ),
                    None => "budget ran out".to_string(),
                };
                let class = self.cause_class(watch, Class::Harness, &mut observed);
                Fail::new(class, what, observed)
            }
            WaitEnd::Impossible(m) => {
                let mut observed = m;
                let default = Class::Product;
                let class = self.cause_class(watch, default, &mut observed);
                Fail::new(class, what, observed)
            }
        }
    }

    /// `env` if vamd is gone, `scenario` if the mock found no rule, else `default`.
    fn cause_class(
        &mut self,
        watch: Option<usize>,
        default: Class,
        observed: &mut String,
    ) -> Class {
        if !self.vamd.alive() || !self.api.healthy() {
            observed.push_str("; vamd is not answering");
            return Class::Env;
        }
        if let Some(i) = watch {
            if let Some(e) = self.ctx.runs[i]
                .events
                .iter()
                .find(|e| bare(e["eventType"].as_str().unwrap_or_default()) == "mock.unmatched")
            {
                observed.push_str(&format!("; the mock matched no rule: {}", e["payload"]));
                // A script that calls a tool the product does not offer yet is a product gap.
                if e["payload"].to_string().contains("tool_not_offered") {
                    return Class::Product;
                }
                return Class::Scenario;
            }
        }
        default
    }

    // ---- steps -------------------------------------------------------------------------------

    fn preflight(&mut self, s: &Scenario) -> Result<(), Fail> {
        if let Some(f) = &self.prepare_error {
            return Err(f.clone());
        }
        let want = match (self.mode_override, s.needs) {
            (Some(m), _) => m,
            (None, Needs::Process) => "process",
            (None, Needs::Firecracker) => "vm",
            _ => return Ok(()),
        };
        if self.node_mode.is_none() {
            let r = self.api.get("/v1/node").map_err(conn)?;
            let mode = r.json()["status"]["guestMode"].as_str().map(String::from);
            self.node_mode = Some(mode);
        }
        match self.node_mode.clone().flatten() {
            Some(m) if m == want => Ok(()),
            other => Err(Fail::new(
                Class::Env,
                format!("{want} guest available (GET /v1/node guestMode: {want})"),
                format!(
                    "{want} guest not available (guestMode: {})",
                    other.unwrap_or_else(|| "absent".into())
                ),
            )),
        }
    }

    fn agent_of(&self, alias: Option<&str>) -> Result<(String, String), Fail> {
        let agents: Vec<&String> = self
            .ctx
            .order
            .iter()
            .filter(|a| self.ctx.pieces[*a].kind == PieceKind::Agent)
            .collect();
        // A literal URN names an agent the scenario did not make (one a marketplace installed).
        if let Some(u) = alias.filter(|a| a.starts_with("urn:vam:agent:")) {
            return Ok((u.to_string(), u.to_string()));
        }
        let a = match alias {
            Some(a) => a.to_string(),
            None if agents.len() == 1 => agents[0].clone(),
            None => {
                return Err(Fail::new(
                    Class::Scenario,
                    "one agent piece, or an `agent:` alias",
                    format!("{} agent pieces given", agents.len()),
                ))
            }
        };
        match self.ctx.pieces.get(&a) {
            Some(p) if p.kind == PieceKind::Agent => Ok((a, p.urn.clone())),
            _ => Err(Fail::new(
                Class::Scenario,
                format!("agent alias `{a}`"),
                "not an agent in `given`",
            )),
        }
    }

    fn playbook_of(&self, alias: &str) -> Result<String, Fail> {
        match self.ctx.pieces.get(alias) {
            Some(p) if p.kind == PieceKind::Playbook => Ok(p.urn.clone()),
            _ => Err(Fail::new(
                Class::Scenario,
                format!("playbook alias `{alias}`"),
                "not a playbook in `given`",
            )),
        }
    }

    fn next_key(&mut self) -> String {
        // Unique across scenarios: vamd replays a run for a repeated idempotency key.
        self.key_seq += 1;
        format!("e2e-{}-{}", self.eff_tag().0, self.key_seq)
    }

    /// POSTs a run, retrying while the agent's workspace is still held by its previous run.
    fn post_run(
        &mut self,
        body: &Value,
        budget: Duration,
        key: Option<&str>,
    ) -> Result<Reply, Fail> {
        let start = Instant::now();
        loop {
            let r = self.api.post_as(key, "/v1/runs", body).map_err(conn)?;
            let busy = !r.ok() && {
                let b = r.body.to_lowercase();
                b.contains("running on workspace") || b.contains("reserved by parked run")
            };
            if !busy || start.elapsed() >= budget || Instant::now() >= self.deadline {
                return Ok(r);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn run_body(
        &mut self,
        urn: &str,
        slug: &str,
        thread: &str,
        prompt: &str,
        playbook: Option<(&str, &Value)>,
        draft: Option<bool>,
    ) -> Value {
        let mut inputs = serde_json::Map::new();
        inputs.insert("prompt".into(), json!(prompt));
        inputs.insert("model".into(), json!(self.model));
        if let (Some(p), true) = (&self.model_provider, self.model != MOCK_MODEL) {
            inputs.insert("model_provider".into(), json!(p));
        }
        let mut spec = json!({
            "agentRef": { "resourceId": { "urn": urn } },
            "workspaceRefUri": format!("volume://{slug}"),
            "threadRef": thread,
            "idempotencyKey": self.next_key(),
        });
        match draft {
            Some(true) => {
                spec["agentRef"]["version"] = json!({ "major": 1, "prerelease": "draft" });
            }
            // The release a world piece makes.
            Some(false) => {
                spec["agentRef"]["version"] = json!({ "major": 1, "minor": 0, "patch": 0 });
            }
            None => {}
        }
        if let Some((pb, extra)) = playbook {
            spec["playbookRef"] = json!({ "resourceId": { "urn": pb } });
            if let Some(o) = extra.as_object() {
                for (k, v) in o {
                    inputs.insert(k.clone(), v.clone());
                }
            }
        }
        spec["inputs"] = Value::Object(inputs);
        json!({ "spec": spec })
    }

    fn start_and_wait(
        &mut self,
        alias: &str,
        identity: Option<&str>,
        body: Value,
        budget: Duration,
        refusal_ok: bool,
        wait: bool,
    ) -> Result<(), Fail> {
        let key = self.key_of(identity)?;
        let r = self.post_run(&body, budget, key.as_deref())?;
        // A start that sent an inline agent or playbook is expected to be refused: accepting it
        // fails the step, once the run it started has ended (so no guest is left running).
        let inline = body.get("inlineAgent").is_some() || body.get("inlinePlaybook").is_some();
        let accepted_inline = (r.ok() && inline).then(|| {
            Fail::new(
                Class::Product,
                "the start with an inline agent or playbook is refused",
                format!("POST /v1/runs -> {} {}", r.status, r.body),
            )
        });
        if !r.ok() {
            if refusal_ok && (400..500).contains(&r.status) {
                self.ctx.last_refusal = Some(r.body);
                self.ctx.last_refusal_status = Some(r.status);
                return Ok(());
            }
            return Err(Fail::new(
                Class::Product,
                "the run starts",
                format!("POST /v1/runs -> {} {}", r.status, r.body),
            ));
        }
        self.ctx.last_refusal = None;
        self.ctx.last_refusal_status = None;
        let v = r.json();
        let rec = RunRec {
            agent: alias.to_string(),
            identity: identity.map(String::from),
            // A message queued behind a busy workspace names the run it will start.
            run_id: steer::queued_run_id(&v).unwrap_or_else(|| {
                v["status"]["runId"]["urn"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            }),
            session_id: v["sessionId"].as_str().unwrap_or_default().to_string(),
            workspace_id: v["workspaceId"].as_str().unwrap_or_default().to_string(),
            thread_ref: v["threadRef"].as_str().unwrap_or_default().to_string(),
            space_id: first_str(&[&v["spaceId"], &v["status"]["spaceId"]]),
            thread_id: first_str(&[&v["threadId"], &v["status"]["threadId"]]),
            agent_urn: body["spec"]["agentRef"]["resourceId"]["urn"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            ..Default::default()
        };
        if rec.run_id.is_empty() {
            return Err(Fail::new(
                Class::Harness,
                "run id in the create response",
                r.body,
            ));
        }
        self.ctx.runs.push(rec);
        let i = self.ctx.runs.len() - 1;
        if !wait {
            return accepted_inline.map_or(Ok(()), Err);
        }
        let what = "the run is terminal or parked";
        let waited = self
            .wait_for(budget, Some(i), |e| {
                let st = e.ctx.runs[i].state.as_str();
                Ok(if is_terminal(st) || st == "RUN_STATE_PAUSED" {
                    Probe::Met
                } else {
                    Probe::Pending
                })
            })
            .map_err(|e| self.wait_fail(e, what, Some(i)));
        match (waited, accepted_inline) {
            (_, Some(f)) => Err(f),
            (w, None) => w,
        }
    }

    /// The workspace name of an agent's runs: a created identity gets its own, and so do draft
    /// runs (vamd binds a workspace to one agent version and refuses a release run on a
    /// workspace a draft run used).
    fn workspace_slug(&self, urn: &str, identity: Option<&str>, draft: Option<bool>) -> String {
        let mut slug = urn.rsplit('/').next().unwrap_or(urn).to_string();
        if let Some(a) = identity.filter(|a| self.ctx.identities.contains_key(*a)) {
            slug = format!("{slug}-{a}");
        }
        if draft == Some(true) {
            slug.push_str("-draft");
        }
        slug
    }

    /// The body of a `playbook` or `agent` piece for the identity `who`, under the run-unique
    /// name `<piece>-<who>-<scenario>-<runTag>` (the `put-draft` rule); the URN is remembered
    /// for `put-draft`, `chat` and `{{urn:<piece>:<as>}}`.
    pub(super) fn draft_body(
        &mut self,
        alias: &str,
        who: Option<&str>,
        scenario_id: &str,
    ) -> Result<(PieceKind, Value), Fail> {
        self.draft_body_of(alias, who, None, scenario_id)
    }

    /// As `draft_body`. `{{ns}}` becomes the writer's `defaultNamespace` (`GET /v1/me`, cached per
    /// identity). With `urn_of`, the body's URN is the one an earlier `put-draft` of the same piece
    /// as `urn_of` wrote (class `scenario` when none), so a second identity aims at it.
    pub(super) fn draft_body_of(
        &mut self,
        alias: &str,
        who: Option<&str>,
        urn_of: Option<&str>,
        scenario_id: &str,
    ) -> Result<(PieceKind, Value), Fail> {
        let rec = self.ctx.pieces.get(alias).cloned().ok_or_else(|| {
            Fail::new(
                Class::Scenario,
                format!("world piece `{alias}` in `given`"),
                "not in `given`",
            )
        })?;
        let wp = self.pieces.get(&rec.piece).cloned().ok_or_else(|| {
            Fail::new(
                Class::Harness,
                format!("world piece `{}`", rec.piece),
                "unknown piece",
            )
        })?;
        let body = wp.body.as_ref().ok_or_else(|| {
            Fail::new(
                Class::Scenario,
                format!("piece `{alias}` has a body"),
                "no body",
            )
        })?;
        let who = who.unwrap_or("bootstrap");
        let name = format!("{alias}-{who}-{scenario_id}-{}", self.eff_tag().0);
        let mut text = self.subst(body.to_string(), &name);
        if text.contains("{{ns}}") {
            let ns = self.namespace_of(if who == "bootstrap" { None } else { Some(who) })?;
            text = text.replace("{{ns}}", &ns);
        }
        let mut body: Value = serde_json::from_str(&text).map_err(|e| {
            Fail::new(
                Class::Harness,
                "a JSON body after substitution",
                e.to_string(),
            )
        })?;
        if let Some(other) = urn_of {
            let urn = self.draft_urn(alias, Some(other)).ok_or_else(|| {
                Fail::new(
                    Class::Scenario,
                    format!("a `put-draft` of `{alias}` as `{other}` before `urnOf: {other}`"),
                    "none yet",
                )
            })?;
            body["spec"]["resourceId"]["urn"] = Value::String(urn.to_string());
        }
        if let Some(urn) = body.pointer("/spec/resourceId/urn").and_then(Value::as_str) {
            self.ctx
                .drafts
                .insert((alias.to_string(), who.to_string()), urn.to_string());
        }
        Ok((wp.kind, body))
    }

    /// The `defaultNamespace` of `GET /v1/me` for the identity (the bootstrap key when `who` is
    /// `None`), asked once and kept for the scenario.
    fn namespace_of(&mut self, who: Option<&str>) -> Result<String, Fail> {
        let slot = who.unwrap_or("bootstrap").to_string();
        if let Some(ns) = self.ctx.namespaces.get(&slot) {
            return Ok(ns.clone());
        }
        let key = self.key_of(who)?;
        let r = self.api.get_as(key.as_deref(), "/v1/me").map_err(conn)?;
        let ns = r.json()["defaultNamespace"]
            .as_str()
            .filter(|n| !n.is_empty())
            .map(String::from);
        let Some(ns) = ns.filter(|_| r.ok()) else {
            return Err(Fail::new(
                Class::Harness,
                format!("GET /v1/me as `{slot}` answers a defaultNamespace (for `{{{{ns}}}}`)"),
                format!(
                    "{} {}",
                    r.status,
                    r.body.chars().take(200).collect::<String>()
                ),
            ));
        };
        self.ctx.namespaces.insert(slot, ns.clone());
        Ok(ns)
    }

    /// The URN a `put-draft` (or inline `chat`) step as `who` wrote or tried for the piece.
    pub(super) fn draft_urn(&self, alias: &str, who: Option<&str>) -> Option<&str> {
        let who = who.unwrap_or("bootstrap");
        self.ctx
            .drafts
            .get(&(alias.to_string(), who.to_string()))
            .map(String::as_str)
    }

    /// The agent a `chat` or `start-playbook` runs: `agent_of`, except that a deferred agent
    /// that is not released has no URN until a `put-draft` step wrote it as `identity`; the run
    /// then names that URN.
    fn agent_for(
        &self,
        agent: Option<&str>,
        identity: Option<&str>,
    ) -> Result<(String, String), Fail> {
        let (alias, urn) = self.agent_of(agent)?;
        let deferred_draft = self
            .ctx
            .pieces
            .get(&alias)
            .and_then(|r| self.pieces.get(&r.piece))
            .is_some_and(|w| w.kind == PieceKind::Agent && w.written_by_step());
        if !deferred_draft {
            return Ok((alias, urn));
        }
        let urn = self
            .draft_urn(&alias, identity)
            .ok_or_else(|| {
                Fail::new(
                    Class::Scenario,
                    format!("a `put-draft` of `{alias}` as this identity before the run"),
                    "none yet",
                )
            })?
            .to_string();
        Ok((alias, urn))
    }

    fn chat(&mut self, c: &Chat, s: &Scenario) -> Result<(), Fail> {
        if let Some(app) = c.app() {
            return self.chat_as_app(c, app, s);
        }
        let identity = c.identity().map(String::from);
        // An inline agent is sent as `inlineAgent`, with no `agentRef`; its URN is the draft's.
        let inline_agent = match c.inline() {
            Some(piece) => {
                let (kind, body) = self.draft_body(piece, identity.as_deref(), &s.id)?;
                if kind != PieceKind::Agent {
                    return Err(Fail::new(
                        Class::Scenario,
                        format!("`inline: {piece}` names an agent piece"),
                        format!("kind {kind:?}"),
                    ));
                }
                Some((piece.to_string(), body))
            }
            None => None,
        };
        let (alias, urn) = match &inline_agent {
            Some((piece, body)) => (
                piece.clone(),
                body.pointer("/spec/resourceId/urn")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            ),
            None => self.agent_for(c.agent(), identity.as_deref())?,
        };
        let inline_playbook = match c.inline_playbook() {
            Some(piece) => {
                let (kind, body) = self.draft_body(piece, identity.as_deref(), &s.id)?;
                if kind != PieceKind::Playbook {
                    return Err(Fail::new(
                        Class::Scenario,
                        format!("`inlinePlaybook: {piece}` names a playbook piece"),
                        format!("kind {kind:?}"),
                    ));
                }
                Some(body)
            }
            None => None,
        };
        self.key_of(identity.as_deref())?;
        let (mode, budget) = match c {
            Chat::Text(_) => (ThreadSel::Mode(ThreadMode::New), self.cfg.step_budget),
            Chat::Full(f) => (
                f.thread.clone(),
                f.budget
                    .as_deref()
                    .and_then(parse_duration)
                    .unwrap_or(self.cfg.step_budget),
            ),
        };
        let slug = self.workspace_slug(&urn, identity.as_deref(), c.draft());
        // A follow-up names its Space and thread by the ids the node reported; a new thread
        // sends only a label (names are labels, never lookups).
        let mut place: Option<(String, String)> = None;
        let thread = match mode {
            ThreadSel::ById(ref by) => {
                let (space, id) = match &by.id {
                    crate::scenario::ThreadIdSel::Latest(_) => (
                        self.ctx.runs[self.last_run()?].space_id.clone(),
                        self.latest_thread_id()?,
                    ),
                    crate::scenario::ThreadIdSel::Remembered(id) => (
                        self.expand_draft_urns(by.space.as_deref().unwrap_or_default(), false)?,
                        self.expand_draft_urns(id, false)?,
                    ),
                };
                place = Some((space, id));
                String::new()
            }
            ThreadSel::Mode(ThreadMode::New) => {
                self.ctx.threads += 1;
                self.thread_name(self.ctx.threads)
            }
            ThreadSel::Label(ref l) => l.name.clone(),
            ThreadSel::Mode(ThreadMode::Continue) => match self
                .ctx
                .runs
                .iter()
                .rev()
                .find(|r| r.agent == alias && r.identity == identity)
            {
                Some(r) => {
                    place = Some((r.space_id.clone(), r.thread_id.clone()));
                    String::new()
                }
                None => {
                    return Err(Fail::new(
                        Class::Scenario,
                        "an earlier chat with this agent to continue",
                        "none",
                    ))
                }
            },
        };
        let prompt = self.chat_prompt(c.text(), s)?;
        let mut body = self.run_body(&urn, &slug, &thread, &prompt, None, c.draft());
        self.put_mentions(&mut body, c.mentions())?;
        if let Some((_, a)) = &inline_agent {
            body["spec"].as_object_mut().map(|o| o.remove("agentRef"));
            body["inlineAgent"] = a["spec"].clone();
        }
        if let Some(p) = &inline_playbook {
            body["inlinePlaybook"] = p["spec"].clone();
        }
        // Extra run `inputs`: what an inline playbook's schema requires, or a value the caller
        // sends that the host must overwrite (a host-written key such as `model_roles`).
        for (k, v) in c.inputs().into_iter().flatten() {
            body["spec"]["inputs"][k] = serde_json::to_value(v).unwrap_or(Value::Null);
        }
        if let Some((space, thread_id)) = place {
            body["spec"]["spaceId"] = json!(space);
            body["spec"]["threadId"] = json!(thread_id);
        } else if let Some(space) = self.created_space() {
            // A `create-space` step made a Space: a new thread goes into it.
            body["spec"]["spaceId"] = json!(space);
        }
        self.grid_pinned |= put_harness(
            &mut body,
            c.harness(),
            self.profile.as_deref(),
            self.grid.as_ref(),
        );
        put_model(&mut body, c.model());
        self.start_and_wait(
            &alias,
            identity.as_deref(),
            body,
            budget,
            c.refused(),
            c.wait(),
        )
    }

    /// A chat step with `app:`: the run starts with the `app` piece's key in `space`, naming no
    /// agent, workspace or version (the host resolves them from the App).
    fn chat_as_app(&mut self, c: &Chat, app: &str, s: &Scenario) -> Result<(), Fail> {
        let space = match c.space() {
            Some(t) => self.expand_draft_urns(t, false)?,
            None => {
                return Err(Fail::new(
                    Class::Scenario,
                    "`space` with `app` on a chat step",
                    "none",
                ))
            }
        };
        self.key_of(Some(app))?;
        self.ctx.mock_rules = s
            .mock
            .iter()
            .filter_map(|m| serde_json::to_value(m).ok())
            .collect();
        // `thread: continue` sends the newest App run's thread id, so a live task is steered.
        let continued = match c.thread_sel() {
            Some(ThreadSel::Mode(ThreadMode::Continue)) => {
                match self.ctx.runs.iter().rev().find(|r| {
                    r.app_run && r.identity.as_deref() == Some(app) && r.space_id == space
                }) {
                    Some(r) => Some(r.thread_id.clone()),
                    None => {
                        return Err(Fail::new(
                            Class::Scenario,
                            "an earlier App chat to continue",
                            "none",
                        ))
                    }
                }
            }
            _ => None,
        };
        let thread = if continued.is_some() {
            String::new()
        } else {
            self.ctx.threads += 1;
            self.thread_name(self.ctx.threads)
        };
        let prompt = self.chat_prompt(c.text(), s)?;
        let mut body = self.run_body("", "", &thread, &prompt, None, None);
        if let Some(spec) = body["spec"].as_object_mut() {
            spec.remove("agentRef");
            spec.remove("workspaceRefUri");
            spec.insert("spaceId".into(), json!(space));
            if let Some(id) = &continued {
                spec.insert("threadId".into(), json!(id));
            }
        }
        // Run inputs such as `surface` (App switches narrowed for this run).
        for (k, v) in c.inputs().into_iter().flatten() {
            body["spec"]["inputs"][k] = serde_json::to_value(v).unwrap_or(Value::Null);
        }
        // An App key may not send `inputs.harness` (AS-R32): only a step that names one sends
        // it, never the bench profile.
        if c.harness().is_some() {
            put_harness(&mut body, c.harness(), None, None);
        }
        put_model(&mut body, c.model());
        let budget = self.cfg.step_budget;
        let r = self.start_and_wait(app, Some(app), body, budget, c.refused(), c.wait());
        if let Some(rec) = self.ctx.runs.last_mut() {
            rec.app_run = true;
        }
        r
    }

    /// The user text of a chat step. The mock reads the `e2e-step:<label>` marker and the
    /// `mock-script:<id>` suffix; a real model gets the text without either.
    fn chat_prompt(&self, text: &str, s: &Scenario) -> Result<String, Fail> {
        if self.verbatim_chat {
            return Ok(crate::bench_slice::slice_prompt(
                text,
                self.model == MOCK_MODEL,
                &s.id,
            ));
        }
        let text =
            &self.expand_chat_text(&self.expand_piece_words(&self.expand_schedule_id(text)))?;
        Ok(if self.model == MOCK_MODEL {
            format!("{} mock-script:{}", text, s.id)
        } else {
            strip_step_marker(text)
        })
    }

    /// `{<alias>.userId|username|USERNAME}`, `{tag}` and remembered `{{var}}` words in a message.
    pub(super) fn expand_chat_text(&self, text: &str) -> Result<String, Fail> {
        if !text.contains('{') {
            return Ok(text.to_string());
        }
        let mut out = self.expand(text, false)?;
        for (name, value) in &self.ctx.cli_vars {
            out = out.replace(&format!("{{{{{name}}}}}"), value);
        }
        Ok(out)
    }

    /// `mentions: [{userId}]` on a run post, placeholders expanded; nothing when none.
    pub(super) fn put_mentions(&self, body: &mut Value, mentions: &[String]) -> Result<(), Fail> {
        if mentions.is_empty() {
            return Ok(());
        }
        let list: Vec<Value> = mentions
            .iter()
            .map(|m| Ok(json!({ "userId": self.expand_chat_text(m)? })))
            .collect::<Result<_, Fail>>()?;
        body["mentions"] = Value::Array(list);
        Ok(())
    }

    fn start_playbook(
        &mut self,
        sp: &crate::scenario::StartPlaybook,
        s: &Scenario,
    ) -> Result<(), Fail> {
        let (alias, urn) = self.agent_for(sp.agent.as_deref(), sp.as_.as_deref())?;
        let pb = self.playbook_of(&sp.playbook)?;
        self.key_of(sp.as_.as_deref())?;
        let slug = self.workspace_slug(&urn, sp.as_.as_deref(), sp.draft);
        self.ctx.threads += 1;
        let thread = self.thread_name(self.ctx.threads);
        let prompt = match (&sp.label, self.model == MOCK_MODEL) {
            (Some(l), true) => format!("e2e-step:{l} Start the playbook mock-script:{}", s.id),
            (None, true) => format!("Start the playbook mock-script:{}", s.id),
            // A real model sees neither the step marker nor the mock script id.
            (_, false) => "Start the playbook".to_string(),
        };
        let inputs: Value = serde_json::to_value(&sp.inputs).unwrap_or(Value::Null);
        let mut body = self.run_body(
            &urn,
            &slug,
            &thread,
            &prompt,
            Some((&pb, &inputs)),
            sp.draft,
        );
        self.grid_pinned |= put_harness(
            &mut body,
            sp.harness.as_ref(),
            self.profile.as_deref(),
            self.grid.as_ref(),
        );
        self.start_and_wait(
            &alias,
            sp.as_.as_deref(),
            body,
            self.cfg.step_budget,
            true,
            true,
        )
    }

    fn last_run(&self) -> Result<usize, Fail> {
        if self.ctx.runs.is_empty() {
            Err(Fail::new(
                Class::Scenario,
                "an earlier run in this scenario",
                "no run started yet",
            ))
        } else {
            Ok(self.ctx.runs.len() - 1)
        }
    }

    /// Pending approvals of the run (tool calls, or gates when `gate`), oldest first, listed as
    /// the identity `key` (approvals are listed per owner).
    fn pending_approvals(
        &self,
        run_id: &str,
        gate: bool,
        key: Option<&str>,
    ) -> Result<Vec<Value>, Fail> {
        Ok(self
            .listed_approvals(run_id, key)?
            .into_iter()
            .filter(|c| (c["kind"].as_str() == Some("APPROVAL_KIND_GATE")) == gate)
            .collect())
    }

    fn listed_approvals(&self, run_id: &str, key: Option<&str>) -> Result<Vec<Value>, Fail> {
        let mut found = Vec::new();
        for v in self.approval_pages(key)? {
            for a in v["approvals"].as_array().cloned().unwrap_or_default() {
                let claims = if a.get("claims").is_some() {
                    &a["claims"]
                } else {
                    &a
                };
                if claims["runId"]["urn"].as_str() == Some(run_id) {
                    found.push(claims.clone());
                }
            }
        }
        Ok(found)
    }

    /// Pending approvals of app-page outside actions (step `outside-action`) listed for `key`
    /// whose run this scenario did not start: vamd raises them under a system run, not a chat
    /// run. Asked only when the scenario's own runs have none.
    fn approvals_of_other_runs(&self, key: Option<&str>) -> Result<Vec<Value>, Fail> {
        let known: std::collections::HashSet<&str> =
            self.ctx.runs.iter().map(|r| r.run_id.as_str()).collect();
        let mut found = Vec::new();
        for v in self.approval_pages(key)? {
            for a in v["approvals"].as_array().cloned().unwrap_or_default() {
                let claims = if a.get("claims").is_some() {
                    a["claims"].clone()
                } else {
                    a
                };
                let run = claims["runId"]["urn"].as_str().unwrap_or_default();
                if !run.is_empty()
                    && !known.contains(run)
                    && claims["stepId"].as_str() == Some(OUTSIDE_ACTION_STEP)
                {
                    found.push(claims);
                }
            }
        }
        Ok(found)
    }

    /// What a parked run waits on, when it has a pending approval or gate.
    fn parked_on(&self, run_id: &str, key: Option<&str>) -> Result<Option<String>, Fail> {
        Ok(self.listed_approvals(run_id, key)?.last().map(|c| {
            if c["kind"].as_str() == Some("APPROVAL_KIND_GATE") {
                format!("gate step `{}`", c["stepId"].as_str().unwrap_or_default())
            } else {
                c["targetToolName"]
                    .as_str()
                    .unwrap_or("a tool call")
                    .to_string()
            }
        }))
    }

    fn decide(
        &mut self,
        gate: bool,
        decision: &str,
        response: Option<Value>,
        step: Option<&str>,
        opts: &DecideOpts,
    ) -> Result<(), Fail> {
        let last = self.last_run()?;
        let budget = self.cfg.step_budget;
        // The latest run that has a pending approval now: with a message queued behind a paused
        // task, the newest run is the queued one and the approval belongs to the task before it.
        // With one run, or when the newest run is the one asking, this is the last run, as before.
        let mut found: Option<(usize, Value)> = None;
        self.wait_for(budget, Some(last), |e| {
            for j in (0..e.ctx.runs.len()).rev() {
                let run_id = e.ctx.runs[j].run_id.clone();
                if run_id.is_empty() {
                    continue;
                }
                let key = match opts.as_.as_deref() {
                    Some(a) => e.key_of(Some(a))?,
                    None => e.run_key(j),
                };
                let a = e
                    .pending_approvals(&run_id, gate, key.as_deref())?
                    .into_iter()
                    .rfind(|c| step.is_none_or(|st| c["stepId"].as_str() == Some(st)));
                if let Some(c) = a {
                    found = Some((j, c));
                    return Ok(Probe::Met);
                }
            }
            if !gate && step.is_none() {
                let key = match opts.as_.as_deref() {
                    Some(a) => e.key_of(Some(a))?,
                    None => e.run_key(last),
                };
                if let Some(c) = e.approvals_of_other_runs(key.as_deref())?.pop() {
                    found = Some((last, c));
                    return Ok(Probe::Met);
                }
            }
            Ok(Probe::Pending)
        })
        .map_err(|e| {
            self.wait_fail(
                e,
                if gate {
                    "a pending gate for the run"
                } else {
                    "a pending approval for the run"
                },
                Some(last),
            )
        })?;
        let (i, claims) = found.expect("probe met");
        let run_id = self.ctx.runs[i].run_id.clone();
        let key = match opts.as_.as_deref() {
            Some(a) => self.key_of(Some(a))?,
            None => self.run_key(i),
        };
        let decision = if opts.amend.is_some() {
            "HITL_DECISION_AMENDED"
        } else {
            decision
        };
        let req_id = claims["requestId"]["urn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let mut body = decide_body(&req_id, decision, response, opts.always);
        if let Some(a) = &opts.amend {
            body["amendedArgs"] = serde_json::to_value(a).unwrap_or(Value::Null);
        }
        let r = match opts.via {
            Some(via) => self.decide_via(via, key.as_deref(), &req_id, decision, &body)?,
            None => self
                .api
                .post_as(
                    key.as_deref(),
                    &format!("/v1/approvals/{}/decide", seg(&req_id)),
                    &body,
                )
                .map_err(conn)?,
        };
        if opts.refused {
            if !(400..500).contains(&r.status) {
                return Err(Fail::new(
                    Class::Product,
                    "the decision is refused (a 4xx answer)",
                    format!("{} {}", r.status, r.body),
                ));
            }
            let still = self
                .pending_approvals(&run_id, gate, key.as_deref())?
                .iter()
                .any(|c| c["requestId"]["urn"].as_str() == Some(req_id.as_str()));
            return if still {
                Ok(())
            } else {
                Err(Fail::new(
                    Class::Product,
                    "the refused approval stays pending",
                    format!("refused with {} but no longer pending", r.status),
                ))
            };
        }
        if !r.ok() {
            return Err(Fail::new(
                Class::Product,
                "the decision is accepted",
                format!("{} {}", r.status, r.body),
            ));
        }
        // Leave PAUSED: the decision resumes the run (or ends it).
        self.wait_for(budget, Some(i), |e| {
            Ok(if e.ctx.runs[i].state != "RUN_STATE_PAUSED" {
                Probe::Met
            } else {
                Probe::Pending
            })
        })
        .map_err(|e| self.wait_fail(e, "the run resumes after the decision", Some(i)))
    }

    /// `approve` / `deny`: a tool approval, or the gate `gate` names (test-only pick by step id).
    fn decide_picked(&mut self, decision: &str, opts: &DecideOpts) -> Result<(), Fail> {
        let gate = opts.gate.clone();
        self.decide(gate.is_some(), decision, None, gate.as_deref(), opts)
    }

    fn decide_gate(&mut self, g: &DecideGate) -> Result<(), Fail> {
        let opts = DecideOpts {
            always: false,
            refused: g.refused,
            as_: g.as_.clone(),
            via: g.via,
            amend: None,
            gate: None,
        };
        self.decide(
            true,
            "HITL_DECISION_SUBMITTED",
            Some(json!({ "option": g.option })),
            g.gate.as_deref(),
            &opts,
        )
    }

    /// `submit`: SUBMITTED with `response` on the newest pending gate with that step id.
    fn submit_gate(&mut self, s: &crate::scenario::Submit) -> Result<(), Fail> {
        let opts = DecideOpts {
            always: false,
            refused: s.refused,
            as_: s.as_.clone(),
            via: None,
            amend: None,
            gate: None,
        };
        let response = serde_json::to_value(&s.response).unwrap_or(Value::Null);
        self.decide(
            true,
            "HITL_DECISION_SUBMITTED",
            Some(response),
            Some(&s.gate),
            &opts,
        )
    }

    fn stop_session(&mut self, agent: Option<&str>) -> Result<(), Fail> {
        let idx = match agent {
            Some(a) => self.ctx.runs.iter().rposition(|r| r.agent == a),
            None => self.ctx.runs.len().checked_sub(1),
        }
        .ok_or_else(|| {
            Fail::new(
                Class::Scenario,
                "a run whose session to stop",
                "no run started yet",
            )
        })?;
        self.refresh(idx)?;
        let sid = self.ctx.runs[idx].session_id.clone();
        let r = self
            .api
            .post(&format!("/v1/sessions/{}/terminate", seg(&sid)), &json!({}))
            .map_err(conn)?;
        if !r.ok() {
            return Err(Fail::new(
                Class::Product,
                "the session terminates",
                format!("{} {}", r.status, r.body),
            ));
        }
        let budget = self.cfg.step_budget;
        self.wait_for(budget, Some(idx), |e| {
            Ok(if is_terminal(&e.ctx.runs[idx].state) {
                Probe::Met
            } else {
                Probe::Pending
            })
        })
        .map_err(|e| self.wait_fail(e, "the run ends after its session is stopped", Some(idx)))
    }

    /// Starts vamd with the scenario's `nodeEnv` over the lane's, and back without it for the
    /// next scenario that names none. Nothing happens while the running node already matches.
    fn apply_node_env(&mut self, s: &Scenario) -> Result<(), Fail> {
        if self.node_env_applied == s.node_env {
            return Ok(());
        }
        self.vamd.set_env(
            s.node_env
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        );
        self.vamd
            .restart()
            .map_err(|e| Fail::new(Class::Env, "vamd restarts with the scenario's nodeEnv", e))?;
        self.node_env_applied = s.node_env.clone();
        // The restarted node may be another guest mode's lane asset away; ask again.
        self.node_mode = None;
        self.wait_healthy()
    }

    fn restart_vamd(
        &mut self,
        node_env: &std::collections::BTreeMap<String, String>,
        s: &Scenario,
    ) -> Result<(), Fail> {
        if !node_env.is_empty() {
            let mut env = s.node_env.clone();
            env.extend(node_env.clone());
            self.vamd
                .set_env(env.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
            // What the next scenario compares its own with, so it gets its settings back.
            self.node_env_applied = env;
        }
        self.vamd
            .restart()
            .map_err(|e| Fail::new(Class::Env, "vamd restarts", e))?;
        self.wait_healthy()?;
        // Let the runs that were open catch up.
        for i in 0..self.ctx.runs.len() {
            self.refresh(i)?;
        }
        Ok(())
    }

    // ---- expectations ------------------------------------------------------------------------

    /// `expect: { node: { fields } }`: `GET /v1/node`, fields as dotted paths from its body.
    fn expect_node(&mut self, n: &crate::scenario::NodeExpect) -> Result<(), Fail> {
        let end = n
            .within
            .as_deref()
            .and_then(parse_duration)
            .map(|d| (Instant::now() + d).min(self.deadline));
        let bad = loop {
            let r = self.api.get("/v1/node").map_err(conn)?;
            let body = r.json();
            let mut bad = field_problems(&body, &n.fields);
            if !r.ok() {
                bad.insert(0, format!("GET /v1/node answered {}", r.status));
            }
            if bad.is_empty() || end.is_none_or(|e| Instant::now() >= e) {
                break bad;
            }
            std::thread::sleep(Duration::from_millis(500));
        };
        if bad.is_empty() {
            Ok(())
        } else {
            Err(Fail::new(
                Class::Product,
                format!(
                    "node reports {}",
                    serde_json::to_string(&n.fields).unwrap_or_default()
                ),
                bad.join("; "),
            ))
        }
    }

    /// The latest run's receipt: `GET /v1/runs/{id}/receipt`. A non-2xx answer is `product`.
    fn fetch_receipt(&mut self, what: &str) -> Result<(String, Value), Fail> {
        let i = self.last_run()?;
        let run_id = self.ctx.runs[i].run_id.clone();
        let path = format!("/v1/runs/{}/receipt", seg(&run_id));
        // A 409 means the receipt is not issued yet (the node issues it as the last
        // step of finishing a run): ask again within the step budget.
        let (budget, deadline) = (self.cfg.step_budget, self.deadline);
        // Runs are the caller's own: read as the identity that started this one.
        let key = self.run_key(i);
        let api = &self.api;
        let r = poll_while_pending(
            || api.get_as(key.as_deref(), &path),
            budget,
            RECEIPT_POLL,
            deadline,
        )
        .map_err(conn)?;
        if !r.ok() {
            return Err(Fail::new(
                Class::Product,
                what.to_string(),
                format!("GET {path} answered {} {}", r.status, r.body),
            ));
        }
        Ok((run_id, r.json()))
    }

    /// `expect: { receipt: { fields } }`: fields are dotted camelCase paths over
    /// `{receipt, modelAppendix, signature}`.
    fn expect_receipt(&mut self, x: &crate::scenario::ReceiptExpect) -> Result<(), Fail> {
        let what = format!(
            "receipt reports {}{}",
            serde_json::to_string(&x.fields).unwrap_or_default(),
            x.lacks
                .as_deref()
                .map(|t| format!(" and lacks `{t}`"))
                .unwrap_or_default()
        );
        let (_, body) = self.fetch_receipt(&what)?;
        let mut bad = field_problems(&body, &x.fields);
        if let Some(text) = x.lacks.as_deref().filter(|t| body.to_string().contains(t)) {
            bad.push(format!("the receipt holds `{text}`"));
        }
        if bad.is_empty() {
            Ok(())
        } else {
            Err(Fail::new(Class::Product, what, bad.join("; ")))
        }
    }

    /// `verify-receipt: { tamper, pack }`: write the receipt (or the evidence pack) under a
    /// scratch directory and run the built `vam` on it with no host and no key.
    fn verify_receipt(&mut self, v: &crate::scenario::VerifyReceipt) -> Result<(), Fail> {
        if v.file.is_some() {
            return self.verify_receipt_file(v);
        }
        let what = match (v.pack, v.tamper) {
            (true, _) => "the evidence pack verifies offline",
            (false, false) => "the receipt verifies offline",
            (false, true) => "a receipt with one changed byte fails verification",
        };
        let envf = |e: String| Fail::new(Class::Env, what, e);
        let (run_id, body) = self.fetch_receipt(what)?;
        let dir = std::env::temp_dir().join(format!(
            "vam-e2e-receipt-{}-{}",
            self.cfg.tag.0,
            run_id.rsplit('/').next().unwrap_or("run")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| envf(e.to_string()))?;
        let cli = std::env::var("VAM_E2E_CLI").ok();
        let (ok, out) = if v.pack {
            let r = self
                .api
                .get(&format!("/v1/runs/{}/evidence", seg(&run_id)))
                .map_err(conn)?;
            if !r.ok() {
                return Err(Fail::new(
                    Class::Product,
                    what,
                    format!("GET evidence answered {} {}", r.status, r.body),
                ));
            }
            let files = r.json()["files"].as_object().cloned().unwrap_or_default();
            if !files.contains_key("receipt.json") {
                return Err(Fail::new(
                    Class::Product,
                    what,
                    "the evidence pack holds no receipt.json",
                ));
            }
            for (name, content) in &files {
                if name.contains('/') || name.contains('\\') || name.contains("..") {
                    return Err(Fail::new(
                        Class::Product,
                        what,
                        format!("unsafe file name {name}"),
                    ));
                }
                std::fs::write(dir.join(name), content.as_str().unwrap_or_default())
                    .map_err(|e| envf(e.to_string()))?;
            }
            if let Some(check) = &v.ledger {
                let text = files
                    .get("ledger.json")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        Fail::new(
                            Class::Product,
                            what,
                            "the evidence pack holds no ledger.json",
                        )
                    })?;
                ledger_verdict(text, check).map_err(|m| Fail::new(Class::Product, what, m))?;
            }
            run_cli(
                cli.as_deref(),
                &["evidence", "verify", &dir.to_string_lossy()],
            )?
        } else {
            let doc = if v.tamper {
                tamper_receipt(&body).ok_or_else(|| {
                    Fail::new(Class::Product, what, "the receipt holds no text to change")
                })?
            } else {
                body
            };
            let file = dir.join("receipt.json");
            std::fs::write(&file, serde_json::to_vec(&doc).unwrap_or_default())
                .map_err(|e| envf(e.to_string()))?;
            run_cli(
                cli.as_deref(),
                &["receipt", "verify", &file.to_string_lossy()],
            )?
        };
        verify_verdict(v.tamper && !v.pack, ok, &out)
            .map_err(|m| Fail::new(Class::Product, what, m))
    }

    /// `expect: { plain-http: refused }`: no 2xx and no API body on plain HTTP, no key sent.
    fn expect_plain_http(&mut self) -> Result<(), Fail> {
        match self.api.probe_plain("/v1/node") {
            Err(_) => Ok(()),
            Ok(r) if !r.ok() && !r.json().is_object() => Ok(()),
            Ok(r) => Err(Fail::new(
                Class::Product,
                "no API answer on plain HTTP (no 2xx, no API body)",
                format!(
                    "plain HTTP answered {}: {}",
                    r.status,
                    r.body.chars().take(200).collect::<String>()
                ),
            )),
        }
    }

    /// `expect: { vmm: jailed }`: the Firecracker process, read from the host's `/proc`.
    fn expect_vmm(&mut self, v: &crate::scenario::VmmExpect) -> Result<(), Fail> {
        use crate::vmm_probe::{judge_seccomp, own_ns, Verdict};
        let under = v.under();
        let own = own_ns();
        let want = format!(
            "Firecracker process jailed under {under}, non-root, own pid and mnt namespaces{}",
            if v.wants_seccomp() {
                ", under a seccomp filter"
            } else {
                ""
            }
        );
        let end = Instant::now() + self.cfg.step_budget;
        loop {
            match judge_seccomp(
                std::path::Path::new("/proc"),
                &under,
                &own,
                v.wants_seccomp(),
            ) {
                Verdict::Jailed(_) if v.is_jailed() => return Ok(()),
                Verdict::Jailed(_) => {
                    return Err(Fail::new(
                        Class::Product,
                        "an unjailed VMM",
                        "the VMM is jailed",
                    ))
                }
                Verdict::Unjailed(p) if !v.is_jailed() => {
                    let _ = p;
                    return Ok(());
                }
                Verdict::Unjailed(p) => return Err(Fail::new(Class::Product, want, p.join("; "))),
                Verdict::Unreadable(m) => return Err(Fail::new(Class::Env, want, m)),
                Verdict::NoProcess if Instant::now() >= end => {
                    return Err(Fail::new(
                        Class::Product,
                        want,
                        "no firecracker process on the host",
                    ))
                }
                Verdict::NoProcess => std::thread::sleep(self.cfg.poll),
            }
        }
    }

    /// An assertion. With `of`, the run at that index is read as if it were the latest.
    fn expect(&mut self, e: &crate::scenario::Expect) -> Result<(), Fail> {
        // `{{run:<index>}}` in an expected value is the run id at that index.
        let ids: Vec<String> = self.ctx.runs.iter().map(|r| r.run_id.clone()).collect();
        let mut e = e.clone();
        let words = self.piece_words();
        let fields = [
            e.fields.as_mut(),
            e.thread_info.as_mut().map(|t| &mut t.fields),
            e.thread_records.as_mut().map(|t| &mut t.fields),
            e.receipt.as_mut().map(|t| &mut t.fields),
        ];
        for f in fields.into_iter().flatten() {
            for v in f.values_mut() {
                delegation::expand_run_ids(v, &ids);
                delegation::expand_piece_words_in(v, &words);
                self.expand_chat_words_in(v)?;
            }
        }
        let borrowed: Vec<(&str, &str, &str)> = words
            .iter()
            .map(|(a, u, n)| (a.as_str(), u.as_str(), n.as_str()))
            .collect();
        // `and` is a second `contains`, so it takes the same placeholders (`{{urn:k2}}`).
        for c in [
            e.thread_records.as_mut().and_then(|t| t.contains.as_mut()),
            e.thread.as_mut().map(|t| &mut t.contains),
        ]
        .into_iter()
        .flatten()
        {
            *c = delegation::expand_words(c, &borrowed);
            *c = self.expand_chat_text(c)?;
        }
        if let Some(c) = e.thread_records.as_mut().and_then(|t| t.and.as_mut()) {
            *c = delegation::expand_words(c, &borrowed);
            *c = self.expand_chat_text(c)?;
        }
        if let Some(n) = e.notifications.as_mut() {
            if let Some(f) = n.fields.as_mut() {
                for v in f.values_mut() {
                    self.expand_chat_words_in(v)?;
                }
            }
        }
        let e = &e;
        let Some(k) = e.of else {
            return self.expect_latest(e);
        };
        if k >= self.ctx.runs.len() {
            return Err(Fail::new(
                Class::Scenario,
                format!("`of: {k}` names a run the scenario has seen"),
                format!("{} run(s) so far", self.ctx.runs.len()),
            ));
        }
        // Move the run to the end for the read, then put it back where it was.
        let rec = self.ctx.runs.remove(k);
        self.ctx.runs.push(rec);
        let r = self.expect_latest(e);
        if let Some(rec) = self.ctx.runs.pop() {
            self.ctx.runs.insert(k, rec);
        }
        r
    }

    /// `expand_chat_text` over every string of a matcher value.
    pub(super) fn expand_chat_words_in(&self, v: &mut serde_yaml::Value) -> Result<(), Fail> {
        match v {
            serde_yaml::Value::String(s) => *s = self.expand_chat_text(s)?,
            serde_yaml::Value::Mapping(m) => {
                for x in m.values_mut() {
                    self.expand_chat_words_in(x)?;
                }
            }
            serde_yaml::Value::Sequence(q) => {
                for x in q.iter_mut() {
                    self.expand_chat_words_in(x)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn expect_latest(&mut self, e: &crate::scenario::Expect) -> Result<(), Fail> {
        if let Some(n) = &e.node {
            return self.expect_node(n);
        }
        if let Some(r) = &e.receipt {
            return self.expect_receipt(r);
        }
        if e.plain_http.is_some() {
            return self.expect_plain_http();
        }
        if let Some(v) = &e.vmm {
            return self.expect_vmm(v);
        }
        if let Some(f) = &e.flood {
            return self.expect_flood(f);
        }
        if let Some(x) = &e.secret_absent {
            return self.expect_secret_absent(x);
        }
        if let Some(x) = &e.grant {
            return self.expect_grant(x);
        }
        if let Some(x) = &e.fire {
            return self.expect_fire(x);
        }
        if let Some(x) = &e.spaces {
            return self.expect_spaces(x);
        }
        if let Some(x) = &e.threads {
            return self.expect_threads(x);
        }
        if let Some(x) = &e.runs {
            return self.expect_runs(x);
        }
        if let Some(x) = &e.scheduled_runs {
            return self.expect_scheduled_runs(x);
        }
        if let Some(x) = &e.ledger {
            return self.expect_ledger(x);
        }
        if let Some(x) = &e.notifications {
            return self.expect_notifications(x);
        }
        if let Some(x) = &e.channel_messages {
            return self.expect_channel_messages(x);
        }
        if let Some(x) = &e.broker_state {
            return self.expect_broker_state(x);
        }
        if let Some(x) = &e.connectors {
            return self.expect_connectors(x);
        }
        if let Some(x) = &e.copies {
            return self.expect_copies(x);
        }
        if let Some(pages) = &e.same_data {
            return self.expect_same_data(pages);
        }
        if let Some(x) = &e.mock_requests {
            return self.expect_mock_requests(x);
        }
        if let Some(x) = &e.agent_stats {
            return self.expect_agent_stats(x);
        }
        if let Some(x) = &e.release_diff {
            return self.expect_release_diff(x);
        }
        if let Some(x) = &e.marketplaces {
            return self.expect_marketplaces(x);
        }
        if let Some(x) = &e.listings {
            return self.expect_listings(x);
        }
        if let Some(x) = &e.catalog {
            return self.expect_catalog(x);
        }
        if let Some(x) = &e.notification_summary {
            return self.expect_notification_summary(x);
        }
        let i = self.last_run();
        if let Some(true) = e.refused {
            if let (Some(want), Some(_)) = (e.status, &self.ctx.last_refusal) {
                match self.ctx.last_refusal_status {
                    Some(got) if got == want => {}
                    Some(got) => {
                        return Err(Fail::new(
                            Class::Product,
                            format!("the start is refused with status {want}"),
                            format!(
                                "status {got}: {}",
                                self.ctx.last_refusal.clone().unwrap_or_default()
                            ),
                        ))
                    }
                    None => {
                        return Err(Fail::new(
                            Class::Scenario,
                            "`status` read after a `chat` step that was refused",
                            "the refusal came from another step, which records no status",
                        ))
                    }
                }
            }
            return match &self.ctx.last_refusal {
                Some(body) => match &e.contains {
                    Some(want) if !body.contains(want.as_str()) => Err(Fail::new(
                        Class::Product,
                        format!("the refusal says `{want}`"),
                        body.clone(),
                    )),
                    _ => Ok(()),
                },
                None => Err(Fail::new(
                    Class::Product,
                    "the start is refused",
                    "the start was accepted",
                )),
            };
        }
        let i = i?;
        let budget = self.cfg.step_budget;
        if let Some(want) = &e.run {
            let want_state = format!("RUN_STATE_{}", want.to_uppercase());
            let w = want_state.clone();
            let settle = self.cfg.settle;
            let mut paused_at: Option<Instant> = None;
            let r = self.wait_for(budget, Some(i), |en| {
                let st = en.ctx.runs[i].state.clone();
                if st == w {
                    return Ok(Probe::Met);
                }
                if is_terminal(&st) {
                    return Ok(Probe::Impossible(format!(
                        "run ended {st} (error {})",
                        en.ctx.runs[i].error
                    )));
                }
                // A run parked on a pending approval or gate will not reach another state by
                // waiting: fail now instead of running out the step budget.
                if st == "RUN_STATE_PAUSED" {
                    let since = *paused_at.get_or_insert_with(Instant::now);
                    if since.elapsed() >= settle {
                        let run_id = en.ctx.runs[i].run_id.clone();
                        let key = en.run_key(i);
                        if let Some(on) = en.parked_on(&run_id, key.as_deref())? {
                            return Ok(Probe::Impossible(format!(
                                "run parked on approval for {on}"
                            )));
                        }
                    }
                } else {
                    paused_at = None;
                }
                Ok(Probe::Pending)
            });
            return r.map_err(|x| self.wait_fail(x, &format!("run {want_state}"), Some(i)));
        }
        if let (Some(name), Some(true)) = (&e.event, e.absent) {
            let (name, tool) = (name.clone(), e.tool.clone());
            let fields = e.fields.clone().unwrap_or_default();
            let settle = self.cfg.settle;
            let what = format!(
                "event {name}{} absent",
                tool.as_ref()
                    .map(|t| format!(" tool={t}"))
                    .unwrap_or_default()
            );
            let mut parked_since: Option<Instant> = None;
            let r = self.wait_for(budget, Some(i), |en| {
                let run = &en.ctx.runs[i];
                let settled = match run.terminal_at {
                    Some(t) => t.elapsed() >= settle,
                    None if run.state == "RUN_STATE_PAUSED" => {
                        parked_since.get_or_insert_with(Instant::now).elapsed() >= settle
                    }
                    None => {
                        parked_since = None;
                        false
                    }
                };
                Ok(absent_verdict(
                    &run.events,
                    &name,
                    tool.as_deref(),
                    &fields,
                    settled,
                ))
            });
            return r.map_err(|x| self.wait_fail(x, &what, Some(i)));
        }
        let seen = Rc::new(RefCell::new(String::new()));
        let (what, check): (String, Check) = if let Some(name) = &e.event {
            let name = name.clone();
            let tool = e.tool.clone();
            let fields = e.fields.clone().unwrap_or_default();
            let settle = self.cfg.settle;
            let parked_since: RefCell<Option<Instant>> = RefCell::new(None);
            (
                format!(
                    "event {name}{}{}",
                    tool.as_ref()
                        .map(|t| format!(" tool={t}"))
                        .unwrap_or_default(),
                    if fields.is_empty() {
                        String::new()
                    } else {
                        format!(
                            " fields={}",
                            serde_json::to_string(&fields).unwrap_or_default()
                        )
                    }
                ),
                Box::new(move |en| {
                    let run = &en.ctx.runs[i];
                    if run
                        .events
                        .iter()
                        .any(|ev| event_matches(ev, &name, tool.as_deref(), &fields))
                    {
                        return Ok(Probe::Met);
                    }
                    // A run parked on an approval or gate emits nothing more by waiting: once
                    // it has stayed parked for the settle time, the event is absent (product).
                    if run.state == "RUN_STATE_PAUSED" {
                        let since = *parked_since.borrow_mut().get_or_insert_with(Instant::now);
                        if since.elapsed() >= settle {
                            return Ok(Probe::Impossible(
                                "the run is parked and the event has not appeared".to_string(),
                            ));
                        }
                    } else {
                        *parked_since.borrow_mut() = None;
                    }
                    Ok(Probe::Pending)
                }),
            )
        } else if e.approval.is_some() || e.gate.is_some() {
            let gate = e.gate.is_some();
            let state = e
                .gate
                .clone()
                .or_else(|| e.approval.clone())
                .unwrap_or_default();
            let family = if gate { "gate" } else { "approval" };
            let tool = e.tool.clone();
            let step = if gate { e.step.clone() } else { None };
            let fields = e.fields.clone().unwrap_or_default();
            let seen = seen.clone();
            let settle = self.cfg.settle;
            let mismatch_since: RefCell<Option<Instant>> = RefCell::new(None);
            (
                format!(
                    "{family} {state}{}{}{}",
                    tool.as_ref()
                        .map(|t| format!(" tool={t}"))
                        .unwrap_or_default(),
                    step.as_ref()
                        .map(|t| format!(" step={t}"))
                        .unwrap_or_default(),
                    if fields.is_empty() {
                        String::new()
                    } else {
                        format!(
                            " fields={}",
                            serde_json::to_string(&fields).unwrap_or_default()
                        )
                    }
                ),
                Box::new(move |en| {
                    if state != "pending" {
                        return Err(Fail::new(
                            Class::Scenario,
                            format!("{family}: pending"),
                            format!("unsupported {family} state `{state}`"),
                        ));
                    }
                    let run_id = en.ctx.runs[i].run_id.clone();
                    let key = en.run_key(i);
                    let mut all = en.pending_approvals(&run_id, gate, key.as_deref())?;
                    if all.is_empty() && !gate {
                        all = en.approvals_of_other_runs(key.as_deref())?;
                    }
                    *seen.borrow_mut() = all
                        .last()
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "(nothing pending)".into());
                    if all
                        .iter()
                        .any(|c| claims_match(c, tool.as_deref(), step.as_deref(), &fields))
                    {
                        return Ok(Probe::Met);
                    }
                    // Claims are fixed when the approval is raised: one that is there and does
                    // not match will not start to. Fail then, not at the end of the budget.
                    if all.is_empty() {
                        *mismatch_since.borrow_mut() = None;
                        return Ok(Probe::Pending);
                    }
                    let since = *mismatch_since.borrow_mut().get_or_insert_with(Instant::now);
                    Ok(if since.elapsed() >= settle {
                        Probe::Impossible(format!(
                            "a {family} is pending but does not match: {}",
                            seen.borrow()
                        ))
                    } else {
                        Probe::Pending
                    })
                }),
            )
        } else if let Some(step) = &e.step {
            let step = step.clone();
            let state = e.state.clone().unwrap_or_default();
            (
                format!("step {step} {state}"),
                Box::new(move |en| {
                    Ok(probe(en.ctx.runs[i].steps.iter().any(|s| {
                        s["stepId"].as_str() == Some(&step) && step_matches(&state, s)
                    })))
                }),
            )
        } else if let Some(f) = &e.file {
            return self.expect_file(f, i);
        } else if let Some(t) = &e.thread {
            return self.expect_thread(t, i);
        } else if let Some(t) = &e.thread_records {
            return self.expect_thread_read(i, ThreadRead::Records(t));
        } else if let Some(t) = &e.thread_info {
            return self.expect_thread_read(i, ThreadRead::Info(t));
        } else {
            return Ok(());
        };
        let r = self.wait_for(budget, Some(i), |en| check(en));
        r.map_err(|x| {
            let mut f = self.wait_fail(x, &what, Some(i));
            let last = seen.borrow();
            if !last.is_empty() {
                f.observed = format!("{}; last pending: {last}", f.observed);
            }
            f
        })
    }

    /// A message of the latest run's thread, read through the thread API of the
    /// run's workspace. While the run is live, or settling after it ended, a miss
    /// is retried; after the settle grace it is a product failure (the endpoint
    /// is missing, or the thread does not hold the message).
    fn expect_thread(&mut self, t: &crate::scenario::ThreadExpect, idx: usize) -> Result<(), Fail> {
        let ws = self.ctx.runs[idx].workspace_id.clone();
        let thread = self.ctx.runs[idx].thread_id.clone();
        let (role, contains) = (t.role.clone(), t.contains.clone());
        let max_bytes = t.max_bytes;
        let mut what = format!("thread {thread} has a {role} message containing {contains:?}");
        if let Some(m) = max_bytes {
            what.push_str(&format!(" of at most {m} bytes"));
        }
        let budget = self.cfg.step_budget;
        let mut seen = String::from("(not read)");
        // An App Space has no thread route (`space_for_route` answers 404), and no run route
        // carries tool-result text (the run events, trajectory, evidence and receipt hold none;
        // the vamd trace cuts it). What the run does show is which mock rule matched
        // (`mock.rule_matched`). So for an App run a tool-result expectation holds when a rule
        // that matched this run is a `lastRole: tool` rule whose `contains` holds the text: the
        // model saw that tool result, or the rule would not have matched. Harness only.
        if self.ctx.runs[idx].app_run && role == "tool" && max_bytes.is_none() {
            let absent = t.absent == Some(true);
            let r = self.wait_for(budget, Some(idx), |en| {
                let hit = tool_result_seen_by_mock(
                    &en.ctx.runs[idx].events,
                    &en.ctx.mock_rules,
                    &contains,
                );
                seen = format!(
                    "{} run events; a matched tool-result mock rule holds the text: {hit}",
                    en.ctx.runs[idx].events.len()
                );
                Ok(match (hit, absent) {
                    (true, true) => {
                        Probe::Impossible(format!("a tool result contains {contains:?}"))
                    }
                    (true, false) | (false, true) => Probe::Met,
                    (false, false) => Probe::Pending,
                })
            });
            return r.map_err(|x| {
                let mut f = self.wait_fail(x, &what, Some(idx));
                f.observed = format!("{}; last read: {seen}", f.observed);
                f
            });
        }
        let r = self.wait_for(budget, Some(idx), |en| {
            // Threads are the caller's own: read as the identity that started the run.
            let key = en.run_key(idx);
            let r = en
                .api
                .get_as(
                    key.as_deref(),
                    &format!(
                        "/v1/workspaces/{}/threads/{}/messages?view=all&limit=500",
                        seg(&ws),
                        seg(&thread)
                    ),
                )
                .map_err(conn)?;
            if !r.ok() {
                seen = format!("GET thread messages -> {} {}", r.status, r.body);
                return Ok(Probe::Pending);
            }
            let body = r.json();
            seen = format!(
                "{} records; integrity {}",
                body["records"].as_array().map(Vec::len).unwrap_or(0),
                body["integrity"]
            );
            if let Some(max) = max_bytes {
                let sizes = thread_message_sizes(&body, &role, &contains);
                let all = thread_message_sizes(&body, &role, "");
                seen.push_str(&format!(
                    "; matching message sizes {sizes:?}; all {role} message sizes {all:?}"
                ));
                return Ok(probe(sizes.iter().any(|n| *n <= max)));
            }
            if t.absent == Some(true) {
                return Ok(if thread_has_message(&body, &role, &contains) {
                    Probe::Impossible(format!("a {role} message contains {contains:?}"))
                } else {
                    Probe::Met
                });
            }
            Ok(if thread_has_message(&body, &role, &contains) {
                Probe::Met
            } else {
                Probe::Pending
            })
        });
        r.map_err(|x| {
            let mut f = self.wait_fail(x, &what, Some(idx));
            f.observed = format!("{}; last read: {seen}", f.observed);
            f
        })
    }

    /// `expect: { thread-records | thread-info }`: read the latest run's thread as the identity
    /// that started it and match; a miss is retried until the settle grace, then a product failure.
    fn expect_thread_read(&mut self, idx: usize, read: ThreadRead<'_>) -> Result<(), Fail> {
        let ws = self.ctx.runs[idx].workspace_id.clone();
        let thread = self.ctx.runs[idx].thread_id.clone();
        let (path, what) = match &read {
            ThreadRead::Records(t) => (
                format!(
                    "/v1/workspaces/{}/threads/{}/messages?view={}&limit=500",
                    seg(&ws),
                    seg(&thread),
                    t.view.as_deref().unwrap_or("all")
                ),
                format!(
                    "thread {thread} records of kind {}{} match {:?}",
                    t.kind,
                    t.role
                        .as_deref()
                        .map(|r| format!(" role {r}"))
                        .unwrap_or_default(),
                    t.fields.keys().collect::<Vec<_>>()
                ),
            ),
            ThreadRead::Info(t) => (
                format!("/v1/workspaces/{}/threads/{}", seg(&ws), seg(&thread)),
                format!(
                    "thread {thread} read matches {:?}",
                    t.fields.keys().collect::<Vec<_>>()
                ),
            ),
        };
        let budget = self.cfg.step_budget;
        let mut seen = String::from("(not read)");
        let absent = matches!(&read, ThreadRead::Records(t) if t.absent == Some(true));
        let r = self.wait_for(budget, Some(idx), |en| {
            // Records can still be written while the run lives: judge an absence after it.
            if absent && !is_terminal(&en.ctx.runs[idx].state) {
                seen = format!("the run is {}", en.ctx.runs[idx].state);
                return Ok(Probe::Pending);
            }
            let key = en.run_key(idx);
            let r = en.api.get_as(key.as_deref(), &path).map_err(conn)?;
            if !r.ok() {
                seen = format!("GET {path} -> {} {}", r.status, r.body);
                return Ok(Probe::Pending);
            }
            let body = r.json();
            let verdict = match &read {
                ThreadRead::Records(t) => thread_records_verdict(&body, t),
                ThreadRead::Info(t) => {
                    let bad = field_problems(&body, &t.fields);
                    if bad.is_empty() {
                        Ok(1)
                    } else {
                        Err(bad.join("; "))
                    }
                }
            };
            Ok(match verdict {
                Ok(_) => Probe::Met,
                Err(why) if absent => {
                    seen = why.clone();
                    Probe::Impossible(why)
                }
                Err(why) => {
                    seen = why;
                    Probe::Pending
                }
            })
        });
        r.map_err(|x| {
            let mut f = self.wait_fail(x, &what, Some(idx));
            f.observed = format!("{}; last read: {seen}", f.observed);
            f
        })
    }

    fn expect_file(
        &mut self,
        f: &crate::scenario::FileExpect,
        default_run: usize,
    ) -> Result<(), Fail> {
        let idx = match f.agent.as_deref() {
            Some(a) => self.ctx.runs.iter().rposition(|r| r.agent == a),
            None => Some(default_run),
        }
        .ok_or_else(|| {
            Fail::new(
                Class::Scenario,
                "a run of that agent",
                "no run for the agent",
            )
        })?;
        let ws = self.ctx.runs[idx].workspace_id.clone();
        // Scenario paths are relative to the agent's workspace directory; the files
        // API addresses the manifest, where that directory is `workspace/`.
        let path = if f.path.starts_with("workspace/") {
            f.path.clone()
        } else {
            format!("workspace/{}", f.path)
        };
        let want_absent = f.absent == Some(true);
        let equals = f.equals.clone();
        let contains = f.contains.clone();
        let what = if want_absent {
            format!("file {path} absent")
        } else if let Some(eq) = &equals {
            format!("file {path} equals {eq:?}")
        } else if let Some(text) = &contains {
            format!("file {path} contains {text:?}")
        } else {
            format!("file {path} present")
        };
        let budget = self.cfg.step_budget;
        let mut seen = String::from("(not read)");
        let r = self.wait_for(budget, Some(idx), |en| {
            // An absence can only be judged once the run's workspace is committed.
            // Workspaces are the caller's own: read as the identity that ran.
            let key = en.run_key(idx);
            let r = en
                .api
                .get_as(
                    key.as_deref(),
                    &format!("/v1/workspaces/{}/files/{}", seg(&ws), path),
                )
                .map_err(conn)?;
            let committed = is_terminal(&en.ctx.runs[idx].state);
            let present = r.ok();
            seen = if present {
                format!("present: {:?}", r.body)
            } else {
                format!("{} {}", r.status, r.body)
            };
            Ok(if want_absent {
                if !present && committed {
                    Probe::Met
                } else if present {
                    Probe::Impossible(format!("file exists: {:?}", r.body))
                } else {
                    Probe::Pending
                }
            } else if let Some(eq) = &equals {
                // A real model's file may end with one newline the task never asked about;
                // a bench trial on a real model reads past it (HH10). The mock stays exact.
                let lenient = en.model != MOCK_MODEL && !eq.ends_with('\n');
                let body = if lenient {
                    r.body.strip_suffix('\n').unwrap_or(&r.body)
                } else {
                    r.body.as_str()
                };
                if present && body == eq.as_str() {
                    Probe::Met
                } else {
                    Probe::Pending
                }
            } else if present && contains.as_deref().is_none_or(|t| r.body.contains(t)) {
                Probe::Met
            } else {
                Probe::Pending
            })
        });
        r.map_err(|x| {
            let mut f = self.wait_fail(x, &what, Some(idx));
            f.observed = format!("{}; last read: {seen}", f.observed);
            f
        })
    }

    fn step(&mut self, s: &Scenario, st: &Step) -> Result<(), Fail> {
        if self.ctx.scenario_id != s.id {
            self.ctx.scenario_id = s.id.clone();
        }
        let r = self.step_dispatch(s, st);
        if r.is_ok() {
            self.notify_observe(st);
            self.channel_observe(st);
        }
        r
    }

    fn step_dispatch(&mut self, s: &Scenario, st: &Step) -> Result<(), Fail> {
        match st {
            Step::Chat(c) => self.chat(c, s),
            Step::Approve(d) => self.decide_picked("HITL_DECISION_APPROVED", &d.opts()),
            Step::Deny(d) => self.decide_picked("HITL_DECISION_REJECTED", &d.opts()),
            Step::DecideGate(g) => self.decide_gate(g),
            Step::Submit(s) => self.submit_gate(s),
            Step::StartPlaybook(sp) => self.start_playbook(sp, s),
            Step::StopSession(r) => self.stop_session(r.agent.as_deref()),
            Step::RestartVamd(r) => self.restart_vamd(&r.node_env, s),
            Step::Sleep(w) => {
                std::thread::sleep(Duration::from_secs(w.secs));
                Ok(())
            }
            Step::Expect(e) => self.expect(e),
            Step::ThreadContext(c) => self.thread_context(c.fail),
            Step::VerifyReceipt(v) => self.verify_receipt(v),
            Step::Send(m) => self.send(m, &s.id),
            Step::Stop(x) => self.stop(x),
            Step::Answer(a) => self.answer(a),
            Step::DecideTogether(d) => self.decide_together(d),
            Step::KillGuest(k) => self.kill_guest(k),
            Step::RemoveSnapshot(r) => self.remove_snapshot(r),
            Step::DamageAppData(d) => self.damage_app_data(d),
            Step::CleanUpAfter(c) => self.clean_up_after(c),
            Step::NodeFilesLack(n) => self.node_files_lack(n),
            Step::BrokerFilesLack(n) => self.broker_files_lack(n),
            Step::SpaceOfApp(a) => self.space_of_app(a),
            Step::PlaceOfApp(a) => self.place_of_app(a),
            Step::CopiesKey(k) => self.copies_key(k),
            Step::CopiesSettings(c) => self.copies_settings(c),
            Step::CopiesStorage(c) => self.copies_storage(c),
            Step::EmptyMachine(m) => self.empty_machine(m),
            Step::Restore(r) => self.restore(r),
            Step::UseMachine(m) => self.use_machine(m),
            Step::SuspendDirEmpty(c) => self.suspend_dir_empty(c),
            Step::WaitSuspended(w) => self.wait_suspended(w),
            Step::WaitPool(w) => self.wait_pool(w),
            Step::Flood(f) => self.flood(f),
            Step::Together(t) => self.together(t),
            Step::SetNode(n) => self.set_node(n),
            Step::FireTrigger(f) => self.fire_trigger(f),
            Step::NodeNotify(x) => self.node_notify(x),
            Step::LinkContact(x) => self.link_contact(x),
            Step::UnlinkContact(x) => self.unlink_contact(x),
            Step::NotifyPrefs(x) => self.notify_prefs(x),
            Step::ChannelClick(x) => self.channel_click(x),
            Step::RevokeGrant(r) => self.revoke_grant(r),
            Step::BearerRequest(b) => self.bearer_request(b, &s.id),
            Step::CreateSpace(c) => self.create_space(c),
            Step::RenameSpace(x) => self.rename_space(x),
            Step::RenameThread(x) => self.rename_thread(x),
            Step::WaitScheduledRun(w) => self.wait_scheduled_run(w),
            Step::WaitRun(w) => self.wait_run(w),
            Step::StreamOpen(x) => self.stream_open(x),
            Step::StreamExpect(x) => self.stream_expect(x),
            Step::StreamText(x) => self.stream_text(x),
            Step::StreamClose(x) => self.stream_close(x),
            Step::VoiceLive(x) => self.voice_live(x),
            Step::VoiceLiveEnd(x) => self.voice_live_end(x),
            Step::StopBroker(x) => self.stop_broker(x),
            Step::StartBroker(x) => self.start_broker(x),
            Step::NotificationMark(m) => self.notification_mark(m),
            Step::ConnectorNode(x) => self.connector_node(x),
            Step::PublishSkill(p) => self.publish_skill_step(p),
            Step::Cli(x) => self.cli_step(x),
            Step::NodeScript(x) => self.node_script_step(x, s),
            Step::ConnectorConnect(x) => self.connector_connect(x),
            Step::ConnectorCheck(x) => self.connector_check(x),
            Step::ApiCall(x) => self.api_call(x),
            Step::MockProvider(x) => self.mock_provider(x),
            Step::EditAgentDraft(x) => self.edit_agent_draft(x),
            Step::ReleaseAgent(x) => self.release_agent(x),
            Step::GitTag(x) => self.git_tag(x),
            Step::MarketplaceAdd(x) => self.marketplace_add(x),
            Step::GitKey(x) => self.git_key(x),
            Step::MarketplacePut(x) => self.marketplace_put(x),
            Step::MarketplaceRefresh(x) => self.marketplace_act("refresh", x),
            Step::MarketplaceInstall(x) => self.marketplace_act("install", x),
            Step::MarketplaceUpdate(x) => self.marketplace_act("update", x),
            Step::CatalogWrite(x) => self.catalog_write(x),
            Step::Login(x) => self.login(x),
            Step::ChangePassword(x) => self.change_password(x),
            Step::IdentityRequest(x) => self.identity_request(x, &s.id),
            Step::PutDraft(x) => self.put_draft(x, &s.id),
            Step::SetRole(x) => self.set_role(x),
            Step::CreateUser(x) => self.create_user(x, &s.id),
            Step::Fix(x) => self.fix(x),
        }
    }
}

/// Puts a step's `harness:` switches into the run's `inputs.harness`; leaves the body as is
/// when the step sets none.
/// `text` without its `e2e-step:<label>` token(s).
pub fn strip_step_marker(text: &str) -> String {
    let marker = vam_inference::mock_script::STEP_MARKER;
    text.split_whitespace()
        .filter(|w| !w.starts_with(marker))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Sets a step's `model:` as the run's `inputs.model`; `none` removes it. Leaves the body as is
/// when the step names none.
fn put_model(body: &mut Value, model: Option<&str>) {
    let Some(m) = model else { return };
    if let Some(inputs) = body["spec"]["inputs"].as_object_mut() {
        if m == "none" {
            inputs.remove("model");
        } else {
            inputs.insert("model".into(), json!(m));
        }
        // A step pinned to the mock (a bench task's free setup chat) is never sent to the real
        // model's provider (HH10: the setup chat of hh9-read-mixed-docs went to the gateway).
        if m == MOCK_MODEL {
            inputs.remove("model_provider");
        }
    }
}

/// Writes the run's `inputs.harness`: the step's own harness, the run's profile and a grid
/// variant's change. Returns `true` when the step sets the grid's switch itself (its value wins).
fn put_harness(
    body: &mut Value,
    harness: Option<&serde_yaml::Value>,
    profile: Option<&str>,
    grid: Option<&(String, Value)>,
) -> bool {
    let mut value = match harness {
        Some(h) => serde_json::to_value(h).unwrap_or(Value::Null),
        None if profile.is_some() || grid.is_some() => json!({}),
        None => return false,
    };
    // The run's profile; a step that names its own keeps it.
    if let (Some(p), Some(o)) = (profile, value.as_object_mut()) {
        o.entry("profile").or_insert_with(|| json!(p));
    }
    let mut pinned = false;
    if let Some((path, v)) = grid {
        if crate::grid::sets(&value, path) {
            pinned = true;
        } else {
            crate::grid::put(&mut value, path, v);
        }
    }
    if let Some(inputs) = body["spec"]["inputs"].as_object_mut() {
        inputs.insert("harness".into(), value);
    }
    pinned
}

/// The text a message part carries: text, tool-call arguments, and a tool
/// result's inner text.
fn part_text(part: &Value, out: &mut String) {
    match part["type"].as_str() {
        Some("text") => out.push_str(part["text"].as_str().unwrap_or_default()),
        Some("tool_use") => out.push_str(part["arguments"].as_str().unwrap_or_default()),
        Some("tool_result") => {
            for inner in part["content"].as_array().into_iter().flatten() {
                part_text(inner, out);
            }
        }
        _ => {}
    }
}

/// Creates (`true`) or removes (`false`) a marker file; a missing one is already removed.
fn set_marker(path: &std::path::Path, on: bool) -> std::io::Result<()> {
    if on {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        return std::fs::write(path, b"");
    }
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

enum ThreadRead<'a> {
    Records(&'a crate::scenario::ThreadRecordsExpect),
    Info(&'a crate::scenario::ThreadInfoExpect),
}

/// Select the records of `kind` (and `message.role`) and require each to match `fields`; at least
/// `min` (default 1) must be selected. `Ok(count)` or the first problems found.
pub fn thread_records_verdict(
    body: &Value,
    t: &crate::scenario::ThreadRecordsExpect,
) -> Result<usize, String> {
    let picked: Vec<&Value> = body["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["kind"].as_str() == Some(t.kind.as_str()))
        .filter(|r| {
            t.role
                .as_deref()
                .is_none_or(|role| r["message"]["role"].as_str() == Some(role))
        })
        .filter(|r| {
            t.contains.as_deref().is_none_or(|want| {
                let mut text = String::new();
                for part in r["message"]["parts"].as_array().into_iter().flatten() {
                    part_text(part, &mut text);
                }
                text.contains(want) && t.and.as_deref().is_none_or(|b| text.contains(b))
            })
        })
        .filter(|r| {
            (t.any != Some(true) && t.absent != Some(true))
                || field_problems(r, &t.fields).is_empty()
        })
        .collect();
    if t.absent == Some(true) {
        return match picked.len() {
            0 => Ok(0),
            n => Err(format!("{n} matching records (want none)")),
        };
    }
    if t.max.is_some_and(|m| picked.len() > m) {
        return Err(format!(
            "{} matching records (want at most {})",
            picked.len(),
            t.max.unwrap_or(0)
        ));
    }
    let min = t.min.unwrap_or(1);
    if picked.len() < min {
        return Err(format!(
            "{} matching records (want at least {min})",
            picked.len()
        ));
    }
    for (i, r) in picked.iter().enumerate() {
        let bad = field_problems(r, &t.fields);
        if !bad.is_empty() {
            return Err(format!(
                "record {i} of {}: {}",
                picked.len(),
                bad.join("; ")
            ));
        }
    }
    Ok(picked.len())
}

/// Does a thread messages response (`{records:[{kind, message:{role, parts[]}}]}`)
/// hold a message of `role` whose text contains `contains`?
pub fn thread_has_message(body: &Value, role: &str, contains: &str) -> bool {
    body["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["kind"].as_str() == Some("message"))
        .filter(|r| r["message"]["role"].as_str() == Some(role))
        .any(|r| {
            let mut text = String::new();
            for part in r["message"]["parts"].as_array().into_iter().flatten() {
                part_text(part, &mut text);
            }
            text.contains(contains)
        })
}

/// Did a `mock.rule_matched` event of the run name a rule of `rules` (the scenario's `mock:`
/// list, in order) with `lastRole: tool` and a `contains` holding `needle`?
pub fn tool_result_seen_by_mock(events: &[Value], rules: &[Value], needle: &str) -> bool {
    events
        .iter()
        .filter(|e| bare(e["eventType"].as_str().unwrap_or_default()) == "mock.rule_matched")
        .any(|e| {
            let payload = match &e["payload"] {
                Value::String(p) => serde_json::from_str(p).unwrap_or(Value::Null),
                other => other.clone(),
            };
            let when = &rules[..]
                .get(payload["rule"].as_u64().unwrap_or(u64::MAX) as usize)
                .map(|r| r["when"].clone())
                .unwrap_or(Value::Null);
            when["lastRole"].as_str() == Some("tool")
                && when["contains"]
                    .as_str()
                    .is_some_and(|c| c.contains(needle))
        })
}

/// The text sizes, in bytes, of the thread messages of `role` whose text contains `contains`.
pub fn thread_message_sizes(body: &Value, role: &str, contains: &str) -> Vec<usize> {
    body["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["kind"].as_str() == Some("message"))
        .filter(|r| r["message"]["role"].as_str() == Some(role))
        .filter_map(|r| {
            let mut text = String::new();
            for part in r["message"]["parts"].as_array().into_iter().flatten() {
                part_text(part, &mut text);
            }
            text.contains(contains).then_some(text.len())
        })
        .collect()
}

/// Maps a scenario's state word to a playbook step status.
pub fn step_matches(want: &str, st: &Value) -> bool {
    let state = st["state"].as_str().unwrap_or_default();
    let outcome = st["outcome"].as_str().unwrap_or_default();
    match want {
        "waiting" => matches!(state, "STEP_STATE_PAUSED" | "STEP_STATE_AVAILABLE"),
        "decided" => state == "STEP_STATE_SUCCESS" && !outcome.is_empty(),
        "succeeded" => state == "STEP_STATE_SUCCESS",
        other => state == format!("STEP_STATE_{}", other.to_uppercase()),
    }
}

/// The value at the dotted key path `path` (`data.outcomePreview`), by exact key names.
/// A numeric segment indexes an array. Nothing is searched for: a wrong path finds nothing.
fn get_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for seg in path.split('.') {
        cur = match cur {
            Value::Object(m) => m.get(seg)?,
            // `key=value` picks the element of an array whose `key` is the string or number
            // `value` (`status.base.runtimes.name=python.version`, `versions.version=3`).
            Value::Array(a) => match seg.split_once('=') {
                Some((k, want)) => a.iter().find(|e| match e.get(k) {
                    Some(Value::String(s)) => s == want,
                    Some(Value::Number(n)) => n.to_string() == want,
                    _ => false,
                })?,
                None => a.get(seg.parse::<usize>().ok()?)?,
            },
            _ => return None,
        };
    }
    Some(cur)
}

/// `{ present: true }` / `{ absent: true }`: the one-key presence matchers, any `fields` family.
fn presence_want(want: &serde_yaml::Value) -> Option<(&'static str, bool)> {
    let map = want.as_mapping()?;
    let mut it = map.iter();
    let (k, v) = it.next()?;
    if it.next().is_some() {
        return None;
    }
    let name = match k.as_str()? {
        "present" => "present",
        "absent" => "absent",
        _ => return None,
    };
    Some((name, v.as_bool()?))
}

/// Does the value at `path` in `root` satisfy `want`? `{ absent: true }` wants no value (or
/// `null`), `{ present: true }` wants one; `false` flips each. The API's proto3 JSON leaves a
/// `false` bool out, so a wanted `false` is also met by an omitted field, but only when the
/// field's parent object exists in the answer: a typo in a parent path still fails.
fn field_matches(root: &Value, path: &str, want: &serde_yaml::Value) -> bool {
    let got = get_path(root, path);
    if let Some((kind, on)) = presence_want(want) {
        let there = got.is_some_and(|g| !g.is_null());
        return there == ((kind == "present") == on);
    }
    if got.is_none() && want.as_bool() == Some(false) {
        return match path.rsplit_once('.') {
            Some((parent, _)) => get_path(root, parent).is_some_and(Value::is_object),
            None => root.is_object(),
        };
    }
    got.is_some_and(|g| value_matches(g, want))
}

/// One line per field of `fields` that `body` does not satisfy.
fn field_problems(
    body: &Value,
    fields: &std::collections::BTreeMap<String, serde_yaml::Value>,
) -> Vec<String> {
    let mut bad = Vec::new();
    for (path, want) in fields {
        let got = get_path(body, path);
        if field_matches(body, path, want) {
            continue;
        }
        match got {
            Some(g) => bad.push(format!("{path}: {g} (want {})", yaml_text(want))),
            None => bad.push(format!("{path}: absent (want {})", yaml_text(want))),
        }
    }
    bad
}

/// Flip one byte inside the signed `receipt` object: the first string leaf gets its last
/// character changed. `None` when the receipt holds no string.
fn tamper_receipt(body: &Value) -> Option<Value> {
    fn flip(v: &mut Value) -> bool {
        match v {
            Value::String(s) if !s.is_empty() => {
                let last = s.pop().unwrap_or('a');
                s.push(if last == 'x' { 'y' } else { 'x' });
                true
            }
            Value::Array(a) => a.iter_mut().any(flip),
            Value::Object(m) => m.values_mut().any(flip),
            _ => false,
        }
    }
    let mut out = body.clone();
    if flip(out.get_mut("receipt")?) {
        Some(out)
    } else {
        None
    }
}

/// Run the built `vam` (path in `cli`) with `args`; `(exit ok, stdout + stderr)`. A missing
/// variable or binary is `env`.
fn run_cli(cli: Option<&str>, args: &[&str]) -> Result<(bool, String), Fail> {
    let want = "the built vam runs (VAM_E2E_CLI)";
    let cli = cli.filter(|c| !c.is_empty()).ok_or_else(|| {
        Fail::new(
            Class::Env,
            want,
            "VAM_E2E_CLI is not set (scripts/e2e/run.sh exports it)",
        )
    })?;
    let out = std::process::Command::new(cli)
        .args(args)
        .output()
        .map_err(|e| Fail::new(Class::Env, want, format!("{cli}: {e}")))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok((out.status.success(), text.trim().to_string()))
}

/// The verdict of `verify-receipt` from the CLI's exit: a plain verify passes on success; a
/// tampered one passes only on failure whose output names the signature.
fn verify_verdict(tamper: bool, ok: bool, out: &str) -> Result<(), String> {
    match (tamper, ok) {
        (false, true) => Ok(()),
        (false, false) => Err(format!("verify failed: {out}")),
        (true, true) => Err("verify passed on a receipt with one changed byte".into()),
        (true, false) if out.to_lowercase().contains("signature") => Ok(()),
        (true, false) => Err(format!("verify failed without naming the signature: {out}")),
    }
}

fn yaml_text(v: &serde_yaml::Value) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

/// Exact JSON equality. The looser forms are `{contains: "text"}`: a string value that holds the
/// text, and `{matches: "regex"}`: a string (or a number, as its text) the regular expression matches (anchor it
/// with `^` and `$` to match the whole value).
fn value_matches(got: &Value, want: &serde_yaml::Value) -> bool {
    if let Some(same) = outcomes::numbers_match(got, want) {
        return same;
    }
    if let Some(map) = want.as_mapping() {
        let mut it = map.iter();
        if let (Some((k, v)), None) = (it.next(), it.next()) {
            if k.as_str() == Some("contains") {
                return match (got.as_str(), v.as_str()) {
                    (Some(g), Some(w)) => g.contains(w),
                    _ => false,
                };
            }
            if k.as_str() == Some("matches") {
                // A number is matched as its text (`^[1-9][0-9]*$` means "above zero").
                let text = match got {
                    Value::Number(n) => Some(n.to_string()),
                    other => other.as_str().map(str::to_string),
                };
                return match (text, v.as_str()) {
                    (Some(g), Some(w)) => regex::Regex::new(w).is_ok_and(|re| re.is_match(&g)),
                    _ => false,
                };
            }
        }
    }
    serde_json::to_value(want)
        .map(|w| *got == w)
        .unwrap_or(false)
}

/// Does a pending approval's claims match `expect: {approval|gate, tool, step, fields}`?
/// `fields` are exact dotted camelCase paths into the claims, as for events.
pub fn claims_match(
    claims: &Value,
    tool: Option<&str>,
    step: Option<&str>,
    fields: &std::collections::BTreeMap<String, serde_yaml::Value>,
) -> bool {
    tool.is_none_or(|t| claims["targetToolName"].as_str() == Some(t))
        && step.is_none_or(|st| claims["stepId"].as_str() == Some(st))
        && fields
            .iter()
            .all(|(path, want)| field_matches(claims, path, want))
}

/// Does run event `ev` (`{eventType, payload}`) match an `expect: {event, tool, fields}`?
/// `event: .., absent: true`: a matching event is a failure now; with none, the step holds once
/// the run has ended or parked and settled (`settled`), and waits until then.
fn absent_verdict(
    events: &[Value],
    name: &str,
    tool: Option<&str>,
    fields: &std::collections::BTreeMap<String, serde_yaml::Value>,
    settled: bool,
) -> Probe {
    if let Some(ev) = events
        .iter()
        .find(|ev| event_matches(ev, name, tool, fields))
    {
        // Name the event itself: a CI failure is often the only evidence.
        Probe::Impossible(format!("an event {name} appeared: {}", event_evidence(ev)))
    } else if settled {
        Probe::Met
    } else {
        Probe::Pending
    }
}

/// One event as failure evidence: its sequence, type and payload, cut to 600 characters.
fn event_evidence(ev: &Value) -> String {
    let payload = match &ev["payload"] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let payload: String = payload.chars().take(600).collect();
    format!(
        "sequence {} {} {}",
        ev["sequence"],
        ev["eventType"].as_str().unwrap_or_default(),
        payload
    )
}

pub fn event_matches(
    ev: &Value,
    name: &str,
    tool: Option<&str>,
    fields: &std::collections::BTreeMap<String, serde_yaml::Value>,
) -> bool {
    if bare(ev["eventType"].as_str().unwrap_or_default()) != bare(name) {
        return false;
    }
    let payload = match &ev["payload"] {
        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::String(s.clone())),
        other => other.clone(),
    };
    if let Some(t) = tool {
        let ok = ["tool_name", "toolName", "tool"]
            .iter()
            .any(|k| get_path(&payload, k).and_then(Value::as_str) == Some(t));
        if !ok {
            return false;
        }
    }
    fields
        .iter()
        .all(|(path, want)| field_matches(&payload, path, want))
}

/// The body of a decision. vamd takes `remember` only with the decision it implies (Always
/// allow with approve, Always deny with reject) and requires a `rejectionReason` on every
/// reject that is not remembered (a remembered one gets its reason from vamd).
fn decide_body(req_id: &str, decision: &str, response: Option<Value>, always: bool) -> Value {
    let mut body = json!({ "requestId": { "urn": req_id }, "decision": decision });
    if let Some(r) = response {
        body["response"] = r;
    }
    if always {
        body["remember"] = json!(match decision {
            "HITL_DECISION_APPROVED" => "REMEMBER_ALWAYS_ALLOW",
            _ => "REMEMBER_ALWAYS_DENY",
        });
    } else if decision == "HITL_DECISION_REJECTED" {
        body["rejectionReason"] = json!("denied by scenario");
    }
    body
}

impl World for Engine {
    fn arrange(&mut self, scenario: &Scenario, _tag: &RunTag) -> Result<Arranged, String> {
        self.arrange_inner(scenario).map_err(|f| f.observed)
    }
    fn cleanup(&mut self, _arranged: Arranged) -> Result<(), String> {
        self.cleanup_inner();
        Ok(())
    }
}

impl StepExecutor for Engine {
    fn exec(&mut self, scenario: &Scenario, position: &str) -> StepOutcome {
        let Some((_, step)) = scenario.steps().find(|(p, _)| p == position) else {
            return StepOutcome::Failed {
                class: Class::Harness,
                expected: format!("step {position}"),
                observed: "no such step".into(),
            };
        };
        let step = step.clone();
        let r = if position == "when.0" {
            self.preflight(scenario)
                .and_then(|_| self.step(scenario, &step))
        } else {
            self.step(scenario, &step)
        };
        match r {
            Ok(()) => StepOutcome::Ok,
            Err(f) => StepOutcome::Failed {
                class: f.class,
                expected: f.expected,
                observed: f.observed,
            },
        }
    }
}

impl Engine {
    /// Arrange, for the driver, with the full failure.
    pub fn arrange_full(&mut self, s: &Scenario) -> Result<Arranged, Fail> {
        self.arrange_inner(s)
    }
    pub fn cleanup_full(&mut self) {
        self.cleanup_inner();
    }

    /// The receipt and the thread of each run of the scenario, for usage (H-0.8). Best effort:
    /// a run that has not ended has no receipt, and a read that fails is `None`; this never
    /// fails a scenario. Call it before `cleanup_full`.
    pub fn measure_runs(&mut self) -> Vec<crate::usage::RunExtra> {
        let mut out = Vec::new();
        for i in 0..self.ctx.runs.len() {
            let mut extra = crate::usage::RunExtra::default();
            if self.prepare_error.is_none() && !self.ctx.runs[i].run_id.is_empty() {
                let _ = self.refresh(i);
                let key = self.run_key(i);
                let (ws, th, run_id) = {
                    let r = &self.ctx.runs[i];
                    (
                        r.workspace_id.clone(),
                        r.thread_id.clone(),
                        r.run_id.clone(),
                    )
                };
                if is_terminal(&self.ctx.runs[i].state) {
                    let path = format!("/v1/runs/{}/receipt", seg(&run_id));
                    let api = &self.api;
                    let r = poll_while_pending(
                        || api.get_as(key.as_deref(), &path),
                        RECEIPT_MEASURE_BUDGET,
                        RECEIPT_POLL,
                        Instant::now() + RECEIPT_MEASURE_BUDGET,
                    );
                    extra.receipt = r.ok().filter(|r| r.ok()).map(|r| r.json());
                }
                if !ws.is_empty() && !th.is_empty() {
                    // As the run's own identity: a member's space is not the bootstrap key's.
                    extra.thread = all_pages(|after| {
                        let r = self.api.get_as(
                            key.as_deref(),
                            &format!(
                                "/v1/workspaces/{}/threads/{}/messages?view=all&limit=500&after={after}",
                                seg(&ws),
                                seg(&th)
                            ),
                        );
                        r.ok().filter(|r| r.ok()).map(|r| r.json())
                    });
                }
                if self.ctx.runs[i].state == "RUN_STATE_PAUSED" {
                    extra.parked_on = self
                        .listed_approvals(&run_id, key.as_deref())
                        .map(|a| approval_kinds(&a))
                        .unwrap_or_default();
                }
            }
            out.push(extra);
        }
        out
    }
    pub fn vamd_log_tail(&self, n: usize) -> String {
        self.vamd.log_tail(n)
    }
    pub fn guest_logs(&self) -> Vec<std::path::PathBuf> {
        self.vamd.guest_logs()
    }
}

/// Every page of a thread messages read as one body: the first page with every page's records.
/// `None` when a page can't be read, so a caller never takes part of a thread for all of it.
pub fn all_pages(mut page: impl FnMut(u64) -> Option<Value>) -> Option<Value> {
    let mut body = page(0)?;
    let mut after = 0;
    let mut last = body.clone();
    while last["hasMore"].as_bool() == Some(true) {
        let next = last["nextAfter"].as_u64().filter(|n| *n > after)?;
        after = next;
        last = page(after)?;
        let more = last["records"].as_array()?.clone();
        body["records"].as_array_mut()?.extend(more);
    }
    body["hasMore"] = json!(false);
    Some(body)
}

fn approval_kinds(claims: &[Value]) -> Vec<String> {
    claims
        .iter()
        .map(|c| c["kind"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// How long usage measurement waits for a receipt that is not issued yet.
const RECEIPT_MEASURE_BUDGET: Duration = Duration::from_secs(3);

/// How often a pending receipt is asked for again.
const RECEIPT_POLL: Duration = Duration::from_millis(250);

// ---- secrets, skills, floods, paging and secret-absent -----------------------------------------

/// What a `flood` step saw: answers by status, and the refusal headers.
#[derive(Debug, Clone, Default)]
struct FloodSeen {
    path: String,
    /// The key the requests used (`None`: the bootstrap key). Never printed.
    key: Option<Secret>,
    by_status: std::collections::BTreeMap<u16, u32>,
    /// `Retry-After` of every 429, as sent (None when the header was missing).
    retry_after: Vec<Option<String>>,
    reasons: std::collections::BTreeSet<String>,
    /// Answers by (status, `errorCode`); the code is empty when the body names none.
    by_code: std::collections::BTreeMap<(u16, String), u32>,
    /// `GET`, or the method the step sent.
    method: String,
}

impl FloodSeen {
    fn limited(&self) -> u32 {
        self.by_status.get(&429).copied().unwrap_or(0)
    }
    fn counts(&self) -> String {
        let parts: Vec<String> = self
            .by_status
            .iter()
            .map(|(s, n)| {
                format!(
                    "{n} x {}",
                    if *s == 0 {
                        "no answer".into()
                    } else {
                        s.to_string()
                    }
                )
            })
            .collect();
        format!("{} {}: {}", self.method, self.path, parts.join(", "))
    }
}

/// Seconds a `Retry-After` value asks for (whole seconds; a date form is not used by vamd).
fn retry_seconds(v: &str) -> Option<u64> {
    v.trim().parse().ok()
}

impl Engine {
    /// `{{name}}` is the piece's own name; `{{urn:<piece>}}` and `{{name:<piece>}}` are the URN
    /// and run-unique name of a piece it `requires`.
    fn subst(&self, text: String, name: &str) -> String {
        let mut text = text
            .replace("{{name}}", name)
            .replace("{{advisorModel}}", &self.advisor_model);
        for (alias, rec) in &self.ctx.pieces {
            text = text
                .replace(&format!("{{{{urn:{alias}}}}}"), &rec.urn)
                .replace(&format!("{{{{name:{alias}}}}}"), &rec.name);
        }
        text
    }

    /// `{{urn:<piece>:<as>}}`: the URN a `put-draft` or an inline `chat` step as `<as>` wrote or
    /// tried for `<piece>` (`encode`: percent-encoded for a path). One that no step produced is
    /// class `scenario`.
    pub(super) fn expand_draft_urns(&self, text: &str, encode: bool) -> Result<String, Fail> {
        let mut out = identity::expand_urns(text, encode, |piece, who| {
            self.draft_urn(piece, Some(who)).map(String::from)
        })
        .map_err(|inner| {
            Fail::new(
                Class::Scenario,
                format!("a `put-draft` or inline `chat` as the identity named by `{{{{urn:{inner}}}}}` before this step"),
                "none yet",
            )
        })?;
        // `{{urn:<piece>}}` (no identity): the URN of a given agent piece.
        for (alias, rec) in &self.ctx.pieces {
            let key = format!("{{{{urn:{alias}}}}}");
            if out.contains(&key) && !rec.urn.is_empty() {
                let urn = if encode {
                    crate::api::seg(&rec.urn)
                } else {
                    rec.urn.clone()
                };
                out = out.replace(&key, &urn);
            }
        }
        // `{{name:<piece>}}`: the run-unique name of a given piece (a secret's binding id).
        for (alias, rec) in &self.ctx.pieces {
            let key = format!("{{{{name:{alias}}}}}");
            if out.contains(&key) && !rec.name.is_empty() {
                out = out.replace(&key, &rec.name);
            }
        }
        // `{{<as>}}`: a word an `identity-request` kept with `remember`.
        for (name, value) in &self.ctx.cli_vars {
            let key = format!("{{{{{name}}}}}");
            if out.contains(&key) {
                let v = if encode {
                    crate::api::seg(value)
                } else {
                    value.clone()
                };
                out = out.replace(&key, &v);
            }
        }
        Ok(out)
    }

    /// The value never leaves `Secret`; an error text from vamd is scrubbed of it.
    fn scrub(&self, text: &str) -> String {
        let mut out = text.to_string();
        for v in self.ctx.secrets.values() {
            if !v.0.is_empty() {
                out = out.replace(&v.0, "<secret>");
            }
        }
        out
    }

    /// A `secret` piece: an org secret with a random value made here and kept in memory. The
    /// value carries characters that percent and JSON encodings change.
    fn put_secret_piece(&mut self, alias: &str, name: &str, wp: &WorldPiece) -> Result<(), Fail> {
        let kind_of_key = wp.auth.as_ref().and_then(|auth| auth["type"].as_str());
        let value = if kind_of_key == Some("google_service_account") {
            crate::token_service::new_key_file()
                .map_err(|e| Fail::new(Class::Harness, "a new Google key file", e))?
        } else {
            format!("tok-{}/+=&\"z", secret_hex(12))
        };
        // Two spellings of an egress secret: `egress: {bindingId, allowedDestinations}` (the
        // binding id is used as written) or `secretKind: egress` with `bindingSuffix` and
        // `allowedDestinations` (the binding id is the run-unique name plus the suffix).
        let (binding_id, kind, destinations) = match (&wp.egress, wp.secret_kind.as_deref()) {
            (Some(spec), _) => (
                spec.binding_id.clone(),
                2,
                spec.allowed_destinations.clone(),
            ),
            (None, kind) => {
                let kind = match kind {
                    None | Some("inference") => 1,
                    Some("egress") => 2,
                    Some(other) => {
                        return Err(Fail::new(
                            Class::Scenario,
                            "a secret kind of inference or egress",
                            format!("kind `{other}` of secret piece `{alias}`"),
                        ))
                    }
                };
                (
                    wp.binding_id.clone().unwrap_or_else(|| {
                        format!("{name}{}", wp.binding_suffix.as_deref().unwrap_or(""))
                    }),
                    kind,
                    wp.allowed_destinations.clone(),
                )
            }
        };
        if let Some(username) = wp.auth.as_ref().and_then(|auth| auth["username"].as_str()) {
            use base64::Engine as _;
            let pair = format!("{username}:{value}");
            let pair = base64::engine::general_purpose::STANDARD.encode(pair);
            let companion = format!("{alias}#pair");
            self.ctx.secrets.insert(companion, Secret(pair));
        }
        self.tell_key_service(alias, &value);
        if wp.deferred {
            self.ctx.secrets.insert(alias.to_string(), Secret(value));
            return Ok(());
        }
        let scope = match wp.scope.as_deref() {
            None | Some("org") => 1,
            Some("user") => 2,
            Some(other) => {
                return Err(Fail::new(
                    Class::Scenario,
                    "a secret scope of org or user",
                    format!("scope `{other}` of secret piece `{alias}`"),
                ))
            }
        };
        let key = self.key_of(wp.owner.as_deref())?;
        let r = self
            .api
            .put_as(
                key.as_deref(),
                "/v1/secrets",
                &json!({
                    "bindingId": binding_id,
                    "value": value,
                    "kind": kind,
                    "scope": scope,
                    "allowedDestinations": destinations,
                    "auth": wp.auth,
                }),
            )
            .map_err(conn)?;
        self.ctx.secrets.insert(alias.to_string(), Secret(value));
        if !r.ok() {
            return Err(Fail::new(
                Class::Harness,
                format!("PUT /v1/secrets for piece `{alias}`"),
                format!("{} {}", r.status, self.scrub(&r.body)),
            ));
        }
        Ok(())
    }

    /// An `mcp-connection` piece: an org OAuth connection registered through
    /// `PUT /v1/mcp/connections` (no live server is contacted for an OAuth connection without
    /// headers), then random access and refresh tokens upserted through
    /// `PUT /v1/mcp/connections/{id}/oauth/tokens`. The access token is kept under the piece's
    /// alias for `secret-absent`; every value is scrubbed from error text.
    fn put_mcp_connection_piece(
        &mut self,
        alias: &str,
        wp: &WorldPiece,
        name: &str,
    ) -> Result<(), Fail> {
        let text = self.subst(
            wp.body.as_ref().map(Value::to_string).unwrap_or_default(),
            name,
        );
        let mut body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let id = body["connectionId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        body["scope"] = json!("org");
        let r = self.api.put("/v1/mcp/connections", &body).map_err(conn)?;
        if !r.ok() {
            return Err(Fail::new(
                Class::Harness,
                format!("PUT /v1/mcp/connections for piece `{alias}`"),
                format!("{} {}", r.status, self.scrub(&r.body)),
            ));
        }
        self.ctx.mcp_connections.push(id.clone());
        let access = format!("mcpa-{}", secret_hex(16));
        let refresh = format!("mcpr-{}", secret_hex(16));
        let client = format!("mcpc-{}", secret_hex(16));
        self.ctx
            .secrets
            .insert(alias.to_string(), Secret(access.clone()));
        self.ctx
            .secrets
            .insert(format!("{alias}#refresh"), Secret(refresh.clone()));
        self.ctx
            .secrets
            .insert(format!("{alias}#client"), Secret(client.clone()));
        let r = self
            .api
            .put(
                &format!("/v1/mcp/connections/{}/oauth/tokens?scope=org", seg(&id)),
                &json!({ "accessToken": access, "refreshToken": refresh, "clientSecret": client }),
            )
            .map_err(conn)?;
        if !r.ok() {
            return Err(Fail::new(
                Class::Harness,
                format!("PUT /v1/mcp/connections/{id}/oauth/tokens for piece `{alias}`"),
                format!("{} {}", r.status, self.scrub(&r.body)),
            ));
        }
        Ok(())
    }

    /// A `skill` piece: `body.spec` is the manifest. It is packed with a `SKILLS.md`, published
    /// as a package and released as 1.0.0, so an agent's `skillRefs` can name it.
    fn publish_skill_piece(&mut self, wp: &WorldPiece, name: &str, urn: &str) -> Result<(), Fail> {
        let piece = &wp.piece;
        let archive = self.skill_package(wp, name, urn)?;
        let r = self
            .api
            .post_file("/v1/skills/packages", "skill.tar.gz", archive)
            .map_err(conn)?;
        if !r.ok() {
            return Err(Fail::new(
                Class::Harness,
                format!("POST /v1/skills/packages for piece `{piece}`"),
                format!("{} {}", r.status, r.body),
            ));
        }
        self.release_skill_piece(piece, urn, None)
    }

    /// `publish-skill: { piece, refused, contains }`: publishes and releases a `deferred` skill
    /// piece as a step, so a refusal at publish is a product result.
    fn publish_skill_step(&mut self, p: &crate::scenario::PublishSkill) -> Result<(), Fail> {
        let rec = self.ctx.pieces.get(&p.piece).cloned().ok_or_else(|| {
            Fail::new(
                Class::Scenario,
                format!("world piece `{}`", p.piece),
                "not in `given`",
            )
        })?;
        let wp = self.pieces.get(&rec.piece).cloned().ok_or_else(|| {
            Fail::new(
                Class::Scenario,
                format!("world piece `{}`", rec.piece),
                "unknown piece",
            )
        })?;
        let archive = self.skill_package(&wp, &rec.name, &rec.urn)?;
        let key = self.key_of(p.as_.as_deref())?;
        let r = self
            .api
            .post_file_as(
                key.as_deref(),
                "/v1/skills/packages",
                "skill.tar.gz",
                archive,
            )
            .map_err(conn)?;
        let shown = format!(
            "{} {}",
            r.status,
            self.scrub(&r.body.chars().take(400).collect::<String>())
        );
        if p.refused {
            if !(400..500).contains(&r.status) {
                return Err(Fail::new(
                    Class::Product,
                    "publishing the skill is refused (a 4xx answer)",
                    shown,
                ));
            }
            for c in &p.contains {
                if !r.body.contains(c.as_str()) {
                    return Err(Fail::new(
                        Class::Product,
                        format!("the refusal contains `{c}`"),
                        shown,
                    ));
                }
            }
            return Ok(());
        }
        if !r.ok() {
            return Err(Fail::new(
                Class::Product,
                "publishing the skill is accepted",
                shown,
            ));
        }
        if !p.release {
            return Ok(());
        }
        self.release_skill_piece(&p.piece, &rec.urn, key.as_deref())?;
        // An agent piece marked `deferred` that requires this skill is released now.
        let agents: Vec<(String, String)> = self
            .ctx
            .pieces
            .values()
            .filter(|r| r.kind == PieceKind::Agent)
            .filter_map(|r| {
                let a = self.pieces.get(&r.piece)?;
                (a.deferred && a.release && a.requires.contains(&p.piece))
                    .then(|| (r.piece.clone(), r.urn.clone()))
            })
            .collect();
        for (piece, urn) in agents {
            let r = self
                .api
                .post_as(
                    key.as_deref(),
                    &format!("/v1/agents/{}/release", seg(&urn)),
                    &json!({ "version": { "major": 1, "minor": 0, "patch": 0 } }),
                )
                .map_err(conn)?;
            if !r.ok() {
                return Err(Fail::new(
                    Class::Harness,
                    format!("release of piece `{piece}`"),
                    format!("{} {}", r.status, r.body),
                ));
            }
        }
        Ok(())
    }

    fn release_skill_piece(
        &mut self,
        piece: &str,
        urn: &str,
        key: Option<&str>,
    ) -> Result<(), Fail> {
        let r = self
            .api
            .post_as(
                key,
                &format!("/v1/skills/packages/{}/release", seg(urn)),
                &json!({ "urn": urn, "version": { "major": 1, "minor": 0, "patch": 0 } }),
            )
            .map_err(conn)?;
        if !r.ok() {
            return Err(Fail::new(
                Class::Harness,
                format!("release of skill piece `{piece}`"),
                format!("{} {}", r.status, r.body),
            ));
        }
        Ok(())
    }

    fn skill_package(&mut self, wp: &WorldPiece, name: &str, urn: &str) -> Result<Vec<u8>, Fail> {
        let piece = &wp.piece;
        let spec = wp
            .body
            .as_ref()
            .and_then(|b| b.get("spec"))
            .cloned()
            .unwrap_or(Value::Null);
        let spec: Value =
            serde_json::from_str(&self.subst(spec.to_string(), name)).unwrap_or(Value::Null);
        let mut files = Vec::new();
        for (dest, src) in &wp.files {
            let base = wp.fixture_dir.clone().unwrap_or_default();
            let bytes = std::fs::read(base.join(src)).map_err(|e| {
                Fail::new(
                    Class::Harness,
                    format!("read fixture file `{src}` of piece `{piece}`"),
                    e.to_string(),
                )
            })?;
            files.push((dest.clone(), bytes));
        }
        let archive = crate::forms::skill_archive(&spec, urn, name, &files)
            .map_err(|e| Fail::new(Class::Harness, format!("pack skill piece `{piece}`"), e))?;
        Ok(archive)
    }

    /// Every page of `GET /v1/approvals` for `key`: the first page, then each
    /// `pagination.nextPageToken` until it is empty (a node that does not page answers one page).
    fn approval_pages(&self, key: Option<&str>) -> Result<Vec<Value>, Fail> {
        let mut pages = Vec::new();
        let mut token = String::new();
        for _ in 0..200 {
            let path = if token.is_empty() {
                "/v1/approvals".to_string()
            } else {
                format!("/v1/approvals?pageToken={}", seg(&token))
            };
            let v = self.api.get_as(key, &path).map_err(conn)?.json();
            token = v["pagination"]["nextPageToken"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            pages.push(v);
            if token.is_empty() {
                break;
            }
        }
        Ok(pages)
    }

    /// `flood: { as, path, count }`: quick GETs with one identity's key. It records what
    /// came back; `expect: { flood }` judges it.
    fn flood(&mut self, f: &crate::scenario::Flood) -> Result<(), Fail> {
        let key = self.key_of(f.as_.as_deref())?;
        let method = f.method.as_deref().unwrap_or("get").to_ascii_uppercase();
        let path = self.expand_draft_urns(&self.expand(&f.path, true)?, true)?;
        let body =
            match &f.body {
                Some(b) => Some(serde_json::to_value(self.expand_value(b)?).map_err(|e| {
                    Fail::new(Class::Scenario, "flood body", format!("not JSON: {e}"))
                })?),
                None => None,
            };
        let answers = self
            .api
            .flood_send(
                key.as_deref(),
                reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET),
                &path,
                body.as_ref(),
                f.count,
            )
            .map_err(conn)?;
        let mut seen = FloodSeen {
            path: path.clone(),
            method: method.clone(),
            key: key.map(Secret),
            ..Default::default()
        };
        for a in &answers {
            *seen.by_status.entry(a.status).or_default() += 1;
            *seen
                .by_code
                .entry((a.status, a.error_code.clone()))
                .or_default() += 1;
            if a.status == 429 {
                seen.retry_after.push(a.retry_after.clone());
            }
            if let Some(r) = &a.reason {
                seen.reasons.insert(r.clone());
            }
        }
        let silent = seen.by_status.get(&0).copied().unwrap_or(0);
        if silent as usize == answers.len() && !answers.is_empty() {
            return Err(Fail::new(
                Class::Env,
                format!("vamd answers {method} {path}"),
                "no request was answered".to_string(),
            ));
        }
        self.ctx.flood = Some(seen);
        Ok(())
    }

    /// `expect: { flood: { rateLimited, retryAfter, recovers } }` over the latest `flood` step.
    fn expect_flood(&mut self, x: &crate::scenario::FloodExpect) -> Result<(), Fail> {
        let what = format!(
            "flood: {}",
            [
                x.rate_limited
                    .as_ref()
                    .map(|a| format!("at least {} answered 429", a.at_least)),
                x.retry_after
                    .as_ref()
                    .map(|_| "429 carries Retry-After".to_string()),
                x.answers
                    .as_ref()
                    .map(|a| format!("{} answer counts match", a.len())),
                x.recovers
                    .filter(|r| *r)
                    .map(|_| "answered again after Retry-After".to_string()),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("; ")
        );
        let Some(seen) = self.ctx.flood.clone() else {
            return Err(Fail::new(
                Class::Scenario,
                what,
                "no `flood` step ran before it",
            ));
        };
        let reasons = if seen.reasons.is_empty() {
            "no X-VAM-Rate-Limited-Reason".to_string()
        } else {
            format!(
                "X-VAM-Rate-Limited-Reason {}",
                seen.reasons.iter().cloned().collect::<Vec<_>>().join(", ")
            )
        };
        if let Some(a) = &x.rate_limited {
            if seen.limited() < a.at_least {
                return Err(Fail::new(
                    Class::Product,
                    what,
                    format!(
                        "{} answered 429, {}; {}",
                        seen.limited(),
                        seen.counts(),
                        reasons
                    ),
                ));
            }
        }
        if let Some(want) = &x.retry_after {
            if want != "present" {
                return Err(Fail::new(
                    Class::Scenario,
                    "retryAfter: present",
                    format!("`retryAfter: {want}` is not a form"),
                ));
            }
            let missing = seen
                .retry_after
                .iter()
                .filter(|v| v.as_deref().and_then(retry_seconds).is_none())
                .count();
            if seen.retry_after.is_empty() || missing > 0 {
                return Err(Fail::new(
                    Class::Product,
                    what,
                    format!(
                        "{} of {} 429 answers carry no Retry-After in seconds ({})",
                        if seen.retry_after.is_empty() {
                            0
                        } else {
                            missing
                        },
                        seen.retry_after.len(),
                        seen.counts()
                    ),
                ));
            }
        }
        if let Some(want) = &x.answers {
            for w in want {
                let got: u32 = seen
                    .by_code
                    .iter()
                    .filter(|((st, code), _)| {
                        *st == w.status && w.error_code.as_ref().is_none_or(|c| c == code)
                    })
                    .map(|(_, n)| *n)
                    .sum();
                if got != w.count {
                    let code = w
                        .error_code
                        .as_ref()
                        .map(|c| format!(" {c}"))
                        .unwrap_or_default();
                    let seen_codes: Vec<String> = seen
                        .by_code
                        .iter()
                        .map(|((st, c), n)| format!("{n} x {st} {c}"))
                        .collect();
                    return Err(Fail::new(
                        Class::Product,
                        what,
                        format!(
                            "{got} answered {}{code}, wanted {}; {} ({})",
                            w.status,
                            w.count,
                            seen.counts(),
                            seen_codes.join(", ")
                        ),
                    ));
                }
            }
        }
        if x.recovers == Some(true) {
            let wait = seen
                .retry_after
                .iter()
                .flatten()
                .filter_map(|v| retry_seconds(v))
                .max()
                .unwrap_or(1)
                .min(30);
            std::thread::sleep(Duration::from_secs(wait) + Duration::from_millis(200));
            let key = seen.key.as_ref().map(|k| k.0.as_str());
            let a = self.api.get_answer(key, &seen.path).map_err(conn)?;
            if !(200..300).contains(&a.status) {
                return Err(Fail::new(
                    Class::Product,
                    what,
                    format!(
                        "after waiting {wait}s the same key was answered {} ({})",
                        a.status,
                        seen.counts()
                    ),
                ));
            }
        }
        Ok(())
    }

    /// [`Self::expect_secret_absent`] for a scenario with no run: the secret (and its companions)
    /// must be in none of the node's connector, MCP connection and secret listings, as read by the
    /// bootstrap key and by every identity the scenario created.
    fn expect_secret_absent_without_run(
        &mut self,
        x: &crate::scenario::SecretAbsent,
        what: &str,
    ) -> Result<(), Fail> {
        self.sync_filebox();
        let Some(value) = self.ctx.secrets.get(&x.secret).map(|v| v.0.clone()) else {
            return Err(Fail::new(
                Class::Scenario,
                what.to_string(),
                format!("`{}` is not a secret piece in `given`", x.secret),
            ));
        };
        let prefix = format!("{}#", x.secret);
        let values: Vec<String> = std::iter::once(value)
            .chain(
                self.ctx
                    .secrets
                    .iter()
                    .filter(|(k, _)| k.starts_with(&prefix))
                    .map(|(_, v)| v.0.clone()),
            )
            .collect();
        // The listings filter rows by the caller, so a member's own connection or secret shows only
        // to that member: every identity the scenario created reads them, besides the bootstrap key.
        let readers: Vec<Option<String>> = std::iter::once(None)
            .chain(self.ctx.identities.values().map(|k| Some(k.0.clone())))
            .collect();
        let mut answered = 0;
        for key in &readers {
            for path in ["/v1/connectors", "/v1/mcp/connections", "/v1/secrets"] {
                let r = self.api.get_as(key.as_deref(), path).map_err(conn)?;
                if screen_listing(r.status, key.is_none(), path, &r.body, &values, what)? {
                    answered += 1;
                }
            }
        }
        // A search that read nothing proves nothing.
        no_listing_answered(answered, what)
    }

    /// `expect: { secret-absent: { secret } }`: no form of the secret's value is in the latest
    /// run's thread, run events, receipt (with its model appendix) or workspace files. A hit
    /// names the form and the place; the value is never put in the failure.
    fn expect_secret_absent(&mut self, x: &crate::scenario::SecretAbsent) -> Result<(), Fail> {
        let what = format!(
            "no form of secret `{}` in what the run left behind",
            x.secret
        );
        if x.node {
            self.expect_secret_not_on_the_node(x, &what)?;
        }
        // A scenario that never started a run (a connector sign-in with no chat) has no thread,
        // receipt or workspace to search: the node's own listings are what it can leak into.
        if self.ctx.runs.is_empty() {
            return self.expect_secret_absent_without_run(x, &what);
        }
        // A run that is still refreshing a token when the values are collected would leave its fresh
        // token out of the search: wait until it is over (or parked), then collect.
        let i = self.last_run()?;
        let budget = self.cfg.step_budget;
        self.wait_for(budget, Some(i), |e| {
            let st = e.ctx.runs[i].state.as_str();
            Ok(if is_terminal(st) || st == "RUN_STATE_PAUSED" {
                Probe::Met
            } else {
                Probe::Pending
            })
        })
        .map_err(|e| {
            self.wait_fail(
                e,
                "the run is over before its secrets are searched for",
                Some(i),
            )
        })?;
        self.sync_filebox();
        let value = match self.ctx.secrets.get(&x.secret) {
            Some(v) => v.0.clone(),
            None => {
                return Err(Fail::new(
                    Class::Scenario,
                    what,
                    format!("`{}` is not a secret piece in `given`", x.secret),
                ))
            }
        };
        // A piece may hold companion values (`<alias>#refresh`, `<alias>#client`): all are judged.
        let companions: Vec<String> = self
            .ctx
            .secrets
            .iter()
            .filter(|(k, _)| k.starts_with(&format!("{}#", x.secret)))
            .map(|(_, v)| v.0.clone())
            .collect();
        let values: Vec<String> = std::iter::once(value.clone()).chain(companions).collect();
        let _ = self.refresh(i);
        let key = self.run_key(i);
        let ws = self.ctx.runs[i].workspace_id.clone();
        let thread = self.ctx.runs[i].thread_id.clone();
        let leak = |place: &str, v: &Value| -> Option<Fail> {
            let mut strings = Vec::new();
            crate::forms::strings_of(v, &mut strings);
            strings.iter().find_map(|t| {
                values
                    .iter()
                    .find_map(|value| crate::forms::find_form(value, t))
                    .map(|form| {
                        Fail::new(
                            Class::Product,
                            what.clone(),
                            format!("the {form} form is in the {place}"),
                        )
                    })
            })
        };

        // Thread messages (every view).
        let r = self
            .api
            .get_as(
                key.as_deref(),
                &format!(
                    "/v1/workspaces/{}/threads/{}/messages?view=all&limit=500",
                    seg(&ws),
                    seg(&thread)
                ),
            )
            .map_err(conn)?;
        if r.ok() {
            if let Some(f) = leak("thread messages", &r.json()) {
                return Err(f);
            }
        }
        // Run events.
        let events = Value::Array(self.ctx.runs[i].events.clone());
        if let Some(f) = leak("run events", &events) {
            return Err(f);
        }
        // The receipt and its model appendix.
        let (_, receipt) = self.fetch_receipt(&what)?;
        if let Some(f) = leak("receipt", &receipt) {
            return Err(f);
        }
        // Workspace files.
        let listing = self
            .api
            .get_as(
                key.as_deref(),
                &format!("/v1/workspaces/{}/files", seg(&ws)),
            )
            .map_err(conn)?;
        if listing.ok() {
            let paths: Vec<String> = listing.json()["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| f["path"].as_str().map(String::from))
                .take(200)
                .collect();
            for path in paths {
                let r = self
                    .api
                    .get_as(
                        key.as_deref(),
                        &format!("/v1/workspaces/{}/files/{}", seg(&ws), path),
                    )
                    .map_err(conn)?;
                if !r.ok() {
                    continue;
                }
                if let Some(form) = values
                    .iter()
                    .find_map(|v| crate::forms::find_form(v, &r.body))
                {
                    return Err(Fail::new(
                        Class::Product,
                        what,
                        format!("the {form} form is in the workspace file {path}"),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Whether a no-run `secret-absent` inspects one listing answer. A 2xx is inspected. A
/// scenario identity's 401 or 403 is skipped (a member may lack `secrets:write`, and a listing
/// it may not read shows it nothing). Any other answer, and any refusal to the bootstrap key,
/// fails with the status: a listing that should have been read and was not proves nothing.
fn listing_must_be_read(
    status: u16,
    bootstrap: bool,
    path: &str,
    what: &str,
) -> Result<bool, Fail> {
    if (200..300).contains(&status) {
        return Ok(true);
    }
    if !bootstrap && (status == 401 || status == 403) {
        return Ok(false);
    }
    let who = if bootstrap {
        "the bootstrap key"
    } else {
        "a scenario identity"
    };
    Err(Fail::new(
        Class::Product,
        what.to_string(),
        format!("GET {path} as {who} answered {status}, so it could not be searched"),
    ))
}

/// One listing answer of a no-run `secret-absent`: fails when the listing could not be read (see
/// [`listing_must_be_read`]) or when any form of a secret value is in its body. An expected denial
/// (a member's 401/403) is searched too, since an error body can carry the value, but is not a
/// readable listing: `Ok(true)` only for an answer that counts as one.
fn screen_listing(
    status: u16,
    bootstrap: bool,
    path: &str,
    body: &str,
    values: &[String],
    what: &str,
) -> Result<bool, Fail> {
    let readable = listing_must_be_read(status, bootstrap, path, what)?;
    let mut strings = Vec::new();
    let mut not_json = false;
    match serde_json::from_str::<Value>(body) {
        Ok(v) => crate::forms::strings_of(&v, &mut strings),
        // A body that is not JSON (a plain-text error) is searched as it is.
        Err(_) => {
            not_json = true;
            strings.push(body.to_string());
        }
    }
    let hit = strings
        .iter()
        .find_map(|t| values.iter().find_map(|v| crate::forms::find_form(v, t)));
    if let Some(form) = hit {
        return Err(Fail::new(
            Class::Product,
            what.to_string(),
            format!("the {form} form is in the answer ({status}) of GET {path}"),
        ));
    }
    // A 2xx that is not a listing (empty, or not JSON) read nothing: counting it as a read listing
    // would let a search that saw no rows pass.
    if readable && not_json {
        return Err(Fail::new(
            Class::Product,
            what.to_string(),
            format!(
                "GET {path} answered {status} with {}, so it could not be searched",
                if body.trim().is_empty() {
                    "an empty body"
                } else {
                    "a body that is not JSON"
                }
            ),
        ));
    }
    Ok(readable)
}

/// The failure of a no-run `secret-absent` that read none of the node's listings.
fn no_listing_answered(answered: usize, what: &str) -> Result<(), Fail> {
    if answered == 0 {
        return Err(Fail::new(
            Class::Scenario,
            what.to_string(),
            "none of /v1/connectors, /v1/mcp/connections, /v1/secrets answered".to_string(),
        ));
    }
    Ok(())
}

/// Calls `get` until it answers something other than 409, or the budget or the
/// scenario deadline is spent; then returns the last answer.
fn poll_while_pending<E>(
    mut get: impl FnMut() -> Result<Reply, E>,
    budget: Duration,
    poll: Duration,
    deadline: Instant,
) -> Result<Reply, E> {
    let start = Instant::now();
    loop {
        let r = get()?;
        if r.status != 409 || start.elapsed() >= budget || Instant::now() >= deadline {
            return Ok(r);
        }
        std::thread::sleep(poll);
    }
}

/// The first non-empty string among the values.
fn first_str(values: &[&Value]) -> String {
    values
        .iter()
        .filter_map(|v| v.as_str())
        .find(|s| !s.is_empty())
        .unwrap_or_default()
        .to_string()
}

/// The pack's `ledger.json` holds each kind in `check.kinds` and none of `check.lacks`.
fn ledger_verdict(text: &str, check: &crate::scenario::LedgerCheck) -> Result<(), String> {
    let doc: Value = serde_json::from_str(text).map_err(|e| format!("ledger.json: {e}"))?;
    let found: Vec<&str> = doc["items"]
        .as_array()
        .map(|a| a.iter().filter_map(|i| i["kind"].as_str()).collect())
        .unwrap_or_default();
    let mut bad = Vec::new();
    for kind in &check.kinds {
        if !found.contains(&kind.as_str()) {
            bad.push(format!("no `{kind}` item (found {found:?})"));
        }
    }
    for text_out in &check.lacks {
        if text.contains(text_out.as_str()) {
            bad.push(format!("ledger.json holds `{text_out}`"));
        }
    }
    if bad.is_empty() {
        Ok(())
    } else {
        Err(bad.join("; "))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_step_pinned_to_the_mock_drops_the_bench_provider() {
        let mut body =
            json!({"spec": {"inputs": {"model": "zai/glm-5", "model_provider": "vercel"}}});
        put_model(&mut body, Some(MOCK_MODEL));
        assert_eq!(body["spec"]["inputs"]["model"], MOCK_MODEL);
        assert!(body["spec"]["inputs"].get("model_provider").is_none());
        let mut real =
            json!({"spec": {"inputs": {"model": "zai/glm-5", "model_provider": "vercel"}}});
        put_model(&mut real, Some("anthropic/claude-haiku-5.5"));
        assert_eq!(real["spec"]["inputs"]["model_provider"], "vercel");
    }

    #[test]
    fn a_tool_result_is_seen_through_the_matched_mock_rule() {
        let rules = vec![
            json!({"when": {"step": "a"}}),
            json!({"when": {"lastRole": "tool", "contains": "refused: x"}}),
        ];
        let ev = |rule: u64| json!({"eventType": "vam.v1.mock.rule_matched", "payload": json!({"rule": rule}).to_string()});
        assert!(super::tool_result_seen_by_mock(
            &[ev(1)],
            &rules,
            "refused:"
        ));
        assert!(!super::tool_result_seen_by_mock(
            &[ev(0)],
            &rules,
            "refused:"
        ));
        assert!(!super::tool_result_seen_by_mock(
            &[ev(9)],
            &rules,
            "refused:"
        ));
    }

    #[test]
    fn a_wanted_false_is_met_by_a_field_the_api_left_out_under_an_existing_parent() {
        let body = json!({"alwaysOffered": true, "target": "x", "card": {"title": "t"}});
        let want = |text: &str| serde_yaml::from_str::<serde_yaml::Value>(text).unwrap();
        // proto3 JSON omits `false`, so an omitted field reads as false when its parent exists
        // (the answer itself, or an object inside it)...
        assert!(field_matches(&body, "missing", &want("false")));
        assert!(field_matches(&body, "card.locked", &want("false")));
        // ...but a typo in the parent path still fails, and so does a parent that is no object.
        assert!(!field_matches(&body, "crad.locked", &want("false")));
        assert!(!field_matches(&body, "card.deeper.locked", &want("false")));
        assert!(!field_matches(&body, "target.locked", &want("false")));
        // It never reads as true, and a present value is compared as before.
        assert!(!field_matches(&body, "missing", &want("true")));
        assert!(!field_matches(&body, "alwaysOffered", &want("false")));
        assert!(field_matches(&body, "alwaysOffered", &want("true")));
        assert!(!field_matches(&body, "missing", &want("x")));
    }

    #[test]
    fn all_pages_reads_every_page_or_nothing() {
        let page = |after: u64| match after {
            0 => {
                Some(json!({"records": [1, 2], "hasMore": true, "nextAfter": 2, "integrity": "ok"}))
            }
            2 => Some(json!({"records": [3], "hasMore": false, "nextAfter": 3})),
            _ => None,
        };
        let v = all_pages(page).unwrap();
        assert_eq!(v["records"], json!([1, 2, 3]));
        assert_eq!(
            (&v["integrity"], &v["hasMore"]),
            (&json!("ok"), &json!(false))
        );
        // A page that fails, or a cursor that does not move, is no thread at all.
        assert!(all_pages(|a| if a == 0 { page(0) } else { None }).is_none());
        assert!(
            all_pages(|_| Some(json!({"records": [], "hasMore": true, "nextAfter": 0}))).is_none()
        );
    }

    #[test]
    fn absent_records_hold_only_when_nothing_matches() {
        let body = serde_json::json!({ "records": [{ "kind": "rollback", "reason": "a" }] });
        let t =
            |y: &str| -> crate::scenario::ThreadRecordsExpect { serde_yaml::from_str(y).unwrap() };
        let none = t("{ kind: compaction, absent: true }");
        assert_eq!(super::thread_records_verdict(&body, &none), Ok(0));
        let other = t("{ kind: rollback, absent: true, fields: { reason: b } }");
        assert_eq!(super::thread_records_verdict(&body, &other), Ok(0));
        let hit = t("{ kind: rollback, absent: true }");
        assert!(super::thread_records_verdict(&body, &hit).is_err());
    }

    #[test]
    fn a_marker_is_set_and_removed_twice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("marker");
        super::set_marker(&path, true).unwrap();
        assert!(path.exists());
        super::set_marker(&path, false).unwrap();
        super::set_marker(&path, false).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn thread_records_verdict_selects_by_kind_and_role_and_counts() {
        use crate::scenario::ThreadRecordsExpect;
        let body = serde_json::json!({"records": [
            {"kind": "message", "message": {"role": "user"}, "author": {"kind": "you"}},
            {"kind": "message", "message": {"role": "assistant"}},
            {"kind": "task_start", "detail": {"source": {"kind": "person"}}},
            {"kind": "task_start", "detail": {"source": {"kind": "person"}}},
        ]});
        let t = |y: &str| -> ThreadRecordsExpect { serde_yaml::from_str(y).unwrap() };
        let ok = t("{ kind: task_start, min: 2, fields: { detail.source.kind: person } }");
        assert_eq!(super::thread_records_verdict(&body, &ok), Ok(2));
        let few = t("{ kind: task_start, min: 3, fields: { detail.source.kind: person } }");
        assert!(super::thread_records_verdict(&body, &few).is_err());
        let one =
            t("{ kind: task_start, any: true, max: 1, fields: { detail.source.kind: person } }");
        assert!(
            super::thread_records_verdict(&body, &one).is_err(),
            "two match, max 1"
        );
        let mixed = serde_json::json!({"records": [
            {"kind": "task_start", "detail": {"source": {"kind": "person"}}},
            {"kind": "task_start", "detail": {"source": {"kind": "report"}}},
        ]});
        let report =
            t("{ kind: task_start, any: true, max: 1, fields: { detail.source.kind: report } }");
        assert_eq!(super::thread_records_verdict(&mixed, &report), Ok(1));
        let none = t("{ kind: task_start, any: true, fields: { detail.source.kind: schedule } }");
        assert!(super::thread_records_verdict(&mixed, &none).is_err());
        let wrong = t("{ kind: task_start, fields: { detail.source.kind: schedule } }");
        assert!(super::thread_records_verdict(&body, &wrong)
            .unwrap_err()
            .contains("record 0"));
        let user = t("{ kind: message, role: user, fields: { author.kind: you } }");
        assert_eq!(super::thread_records_verdict(&body, &user), Ok(1));
        let abs = t("{ kind: message, role: assistant, fields: { author: { absent: true } } }");
        assert_eq!(super::thread_records_verdict(&body, &abs), Ok(1));
        let none = t("{ kind: message, role: tool, fields: { author: { absent: true } } }");
        assert!(super::thread_records_verdict(&body, &none).is_err());
        // `contains` picks the records whose text holds it, so a field can be said of one message.
        let body = serde_json::json!({"records": [
            {"kind": "message", "message": {"role": "user", "parts": [{"type": "text", "text": "hello"}]}, "author": {"kind": "you"}},
            {"kind": "message", "message": {"role": "user", "parts": [{"type": "text", "text": "<vam:report x>"}]}, "author": {"kind": "your_agent"}},
        ]});
        let rep = t("{ kind: message, role: user, contains: '<vam:report', fields: { author.kind: your_agent } }");
        assert_eq!(super::thread_records_verdict(&body, &rep), Ok(1));
        let both = t("{ kind: message, role: user, contains: '<vam:report', and: 'x>', max: 1 }");
        assert_eq!(super::thread_records_verdict(&body, &both), Ok(1));
        let none = t("{ kind: message, role: user, contains: '<vam:report', and: 'zzz' }");
        assert!(super::thread_records_verdict(&body, &none).is_err());
        let few = t("{ kind: message, role: user, max: 1 }");
        assert!(super::thread_records_verdict(&body, &few)
            .unwrap_err()
            .contains("at most"));
        let all = t("{ kind: message, role: user, fields: { author.kind: your_agent } }");
        assert!(super::thread_records_verdict(&body, &all).is_err());
    }

    #[test]
    fn empty_array_matches_exactly() {
        let body = serde_json::json!({"children": [], "origin": {"kind": "person"}});
        let f: std::collections::BTreeMap<String, serde_yaml::Value> =
            serde_yaml::from_str("{ children: [], origin.kind: person }").unwrap();
        assert!(super::field_problems(&body, &f).is_empty());
        let body = serde_json::json!({"children": [1]});
        assert_eq!(super::field_problems(&body, &f).len(), 2);
    }

    use super::*;

    #[test]
    fn a_secret_search_that_read_no_listing_fails_as_a_scenario_problem() {
        let e = no_listing_answered(0, "no form of secret `x`").unwrap_err();
        assert_eq!(e.class, Class::Scenario);
        assert!(no_listing_answered(1, "w").is_ok());
    }

    #[test]
    fn a_failed_required_listing_fails_the_secret_search_with_its_status() {
        // A member's 500 on the connector listing is not a skip, even when other listings read clean.
        let e = listing_must_be_read(500, false, "/v1/connectors", "w").unwrap_err();
        assert_eq!(e.class, Class::Product);
        assert!(e.observed.contains("500"), "{}", e.observed);
        assert!(e.observed.contains("/v1/connectors"), "{}", e.observed);
        // The bootstrap key is never expected to be refused.
        assert!(listing_must_be_read(403, true, "/v1/secrets", "w").is_err());
        // A member without the scope for a listing is an expected denial: skipped.
        assert!(!listing_must_be_read(403, false, "/v1/secrets", "w").unwrap());
        assert!(listing_must_be_read(200, false, "/v1/connectors", "w").unwrap());
        assert!(listing_must_be_read(200, true, "/v1/secrets", "w").unwrap());
    }

    #[test]
    fn a_secret_in_an_expected_denial_body_fails_the_secret_search() {
        let values = vec!["sk-live-0123456789abcdef".to_string()];
        let leak = r#"{"error":"bad token sk-live-0123456789abcdef"}"#;
        // A member's 403 whose error body carries the value is a leak, not a skip.
        let e = screen_listing(403, false, "/v1/secrets", leak, &values, "w").unwrap_err();
        assert_eq!(e.class, Class::Product);
        assert!(e.observed.contains("/v1/secrets"), "{}", e.observed);
        assert!(!e.observed.contains("sk-live"), "{}", e.observed);
        // So is a plain-text denial body.
        let plain = "denied: sk-live-0123456789abcdef";
        assert!(screen_listing(401, false, "/v1/secrets", plain, &values, "w").is_err());
        // A clean denial is searched but not counted as a readable listing.
        let clean = r#"{"error":"forbidden"}"#;
        assert!(!screen_listing(403, false, "/v1/secrets", clean, &values, "w").unwrap());
        assert!(screen_listing(200, false, "/v1/secrets", "[]", &values, "w").unwrap());
        // A required read that fails still fails, whatever its body.
        assert!(screen_listing(500, false, "/v1/connectors", clean, &values, "w").is_err());
        assert!(screen_listing(403, true, "/v1/connectors", clean, &values, "w").is_err());
    }

    #[test]
    fn an_empty_or_invalid_200_listing_fails_the_secret_search() {
        let values = vec!["sk-live-0123456789abcdef".to_string()];
        // A 2xx that is not a listing proves nothing, whoever reads it.
        for body in ["", "  \n", "<html>ok</html>", "not json"] {
            for bootstrap in [true, false] {
                let e = screen_listing(200, bootstrap, "/v1/connectors", body, &values, "w")
                    .unwrap_err();
                assert_eq!(e.class, Class::Product, "{body:?}");
                assert!(e.observed.contains("/v1/connectors"), "{}", e.observed);
                assert!(e.observed.contains("200"), "{}", e.observed);
            }
        }
        let e = screen_listing(200, true, "/v1/secrets", "", &values, "w").unwrap_err();
        assert!(e.observed.contains("empty body"), "{}", e.observed);
        // A leak in such a body is still the leak that is named, not hidden by the new failure.
        let e = screen_listing(
            200,
            true,
            "/v1/secrets",
            "oops sk-live-0123456789abcdef",
            &values,
            "w",
        )
        .unwrap_err();
        assert!(
            e.observed.contains("form is in the answer"),
            "{}",
            e.observed
        );
        assert!(!e.observed.contains("sk-live"), "{}", e.observed);
        // Valid JSON, even an empty one, is a listing that was read.
        assert!(screen_listing(200, true, "/v1/secrets", "{}", &values, "w").unwrap());
        assert!(screen_listing(200, false, "/v1/secrets", "[]", &values, "w").unwrap());
        // An expected denial with a plain-text body stays a skip, as before.
        assert!(!screen_listing(403, false, "/v1/secrets", "forbidden", &values, "w").unwrap());
    }

    struct NoVamd;
    impl crate::vamd::Vamd for NoVamd {
        fn start(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn stop(&mut self) {}
        fn restart(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn base_url(&self) -> String {
            "http://127.0.0.1:1".into()
        }
        fn alive(&mut self) -> bool {
            false
        }
        fn log_tail(&self, _: usize) -> String {
            String::new()
        }
    }

    pub(in crate::engine) fn engine() -> Engine {
        Engine::new(
            Api::new("http://127.0.0.1:1", "k", "tag"),
            Box::new(NoVamd),
            Cfg::new(RunTag("abc123".into())),
            Vec::new(),
        )
    }

    /// An engine that knows two org identities, `ada` and `bob`.
    pub(in crate::engine) fn engine_with_people() -> Engine {
        let mut e = engine();
        e.begin();
        for (alias, id, name) in [
            ("ada", "usr_aaa", "Ada.Lovelace@x.test"),
            ("bob", "usr_bbb", "bob"),
        ] {
            e.ctx.accounts.insert(
                alias.into(),
                crate::engine::identity::Account {
                    username: name.into(),
                    user_id: id.into(),
                    current: crate::engine::Secret(String::new()),
                    previous: None,
                    session: None,
                    previous_session: None,
                },
            );
        }
        e
    }

    #[test]
    fn chat_and_send_mentions_are_sent_as_user_ids() {
        let e = engine_with_people();
        let mut body = serde_json::json!({ "spec": {} });
        e.put_mentions(&mut body, &["{ada.userId}".into(), "usr_literal".into()])
            .unwrap();
        assert_eq!(
            body["mentions"],
            serde_json::json!([{ "userId": "usr_aaa" }, { "userId": "usr_literal" }])
        );
        let mut none = serde_json::json!({ "spec": {} });
        e.put_mentions(&mut none, &[]).unwrap();
        assert!(none.get("mentions").is_none());
        let err = e
            .put_mentions(&mut none, &["{zed.userId}".into()])
            .unwrap_err();
        assert_eq!(err.class, Class::Scenario);
        // The steps parse with and without the field.
        let chat: Step =
            serde_yaml::from_str("chat: { text: hi, mentions: ['{ada.userId}'] }").unwrap();
        let Step::Chat(c) = chat else {
            panic!("a chat")
        };
        assert_eq!(c.mentions(), ["{ada.userId}".to_string()]);
        let send: Step =
            serde_yaml::from_str("send: { text: hi, mentions: ['{bob.userId}'], mode: queue }")
                .unwrap();
        let Step::Send(m) = send else {
            panic!("a send")
        };
        assert_eq!(m.mentions, ["{bob.userId}".to_string()]);
    }

    #[test]
    fn a_member_alias_without_a_key_is_a_scenario_error_and_an_owner_gets_the_bootstrap_key() {
        let mut e = engine();
        for (name, role) in [("boss", None), ("mem", Some("Member"))] {
            let wp: WorldPiece = serde_yaml::from_str(&format!(
                "piece: {name}\nkind: org\n{}",
                role.map(|r| format!("role: {r}\n")).unwrap_or_default()
            ))
            .unwrap();
            e.pieces.insert(name.into(), wp);
            e.ctx.pieces.insert(
                name.into(),
                PieceRec {
                    kind: PieceKind::Org,
                    piece: name.into(),
                    urn: String::new(),
                    name: String::new(),
                },
            );
        }
        assert_eq!(e.cli_key("boss").unwrap(), "k");
        let err = e.cli_key("mem").unwrap_err();
        assert_eq!(err.class, Class::Scenario);
        assert!(err.expected.contains("a key for `mem`"));
    }

    /// The names a scenario run uses: piece name, thread names, idempotency key.
    fn names(e: &mut Engine) -> (String, String, String, String) {
        e.begin();
        let piece = piece_name("agent-plain", "some-task", &e.eff_tag());
        let key = e.next_key();
        (piece, e.thread_name(1), e.thread_name(2), key)
    }

    #[test]
    fn plain_runs_keep_todays_names() {
        let mut e = engine();
        let (piece, t1, t2, key) = names(&mut e);
        assert_eq!(piece, "agent-plain-some-task-abc123");
        assert_eq!((t1.as_str(), t2.as_str()), ("t1", "t2"));
        assert_eq!(key, "e2e-abc123-1");
        e.set_trial("some-task", None);
        assert_eq!(names(&mut e).0, "agent-plain-some-task-abc123");
    }

    #[test]
    fn k_trials_of_one_scenario_share_no_name() {
        let mut e = engine();
        let mut seen = Vec::new();
        for scenario in ["some-task", "other-task"] {
            for model in ["mock-model", "other/model"] {
                for n in 1..=3 {
                    e.set_trial(scenario, Some((model, n)));
                    seen.push(names(&mut e));
                }
            }
        }
        for (a, x) in seen.iter().enumerate() {
            for y in &seen[a + 1..] {
                assert_ne!(x.0, y.0, "piece names");
                assert_ne!(x.1, y.1, "first thread names");
                assert_ne!(x.2, y.2, "second thread names");
                assert_ne!(x.3, y.3, "idempotency keys");
            }
        }
        e.set_trial("some-task", None);
        assert_eq!(names(&mut e).1, "t1");
    }

    #[test]
    fn trial_names_fit_the_64_character_limit() {
        let mut e = engine();
        e.set_trial("some-task", Some(("anthropic/claude-haiku-4.5", 10)));
        e.begin();
        let alias = "org-admin-with-a-very-long-alias";
        let long = piece_name(
            alias,
            "a-scenario-id-that-is-long-enough-to-matter-here",
            &e.eff_tag(),
        );
        let user = identity_name(&long, alias, &e.eff_tag().0);
        assert!(user.len() <= 64, "{user}");
        assert!(user.ends_with(&e.eff_tag().0), "{user}");
    }

    #[test]
    fn absent_event_holds_when_settled_and_fails_when_one_appears() {
        let none = std::collections::BTreeMap::new();
        let ev = vec![
            json!({ "eventType": "vam.v1.tool.invoked", "payload": { "tool_name": "write_file" } }),
        ];
        let v = absent_verdict(&ev, "tool.invoked", Some("load_skill"), &none, true);
        assert!(matches!(v, Probe::Met));
        let v = absent_verdict(&ev, "tool.invoked", Some("load_skill"), &none, false);
        assert!(matches!(v, Probe::Pending));
        let v = absent_verdict(&ev, "tool.invoked", Some("write_file"), &none, true);
        assert!(matches!(v, Probe::Impossible(_)));
    }

    /// The failure names the event that should not be there, payload included.
    #[test]
    fn an_absent_event_that_appears_is_named_in_the_failure() {
        let mut fields = std::collections::BTreeMap::new();
        fields.insert(
            "data.disposition".to_string(),
            serde_yaml::Value::String("ALLOW".into()),
        );
        let ev = vec![json!({
            "sequence": 41,
            "eventType": "vam.v1.egress.decided",
            "payload": r#"{"data":{"domain":"leak.example","port":443,"disposition":"ALLOW","policyId":"gen-1"}}"#
        })];
        let Probe::Impossible(m) = absent_verdict(&ev, "egress.decided", None, &fields, true)
        else {
            panic!("an ALLOW must fail the absent check");
        };
        assert!(m.contains("sequence 41"), "{m}");
        assert!(m.contains("leak.example") && m.contains("gen-1"), "{m}");
    }

    #[test]
    fn harness_goes_into_the_run_inputs_and_is_absent_when_unset() {
        let base = json!({ "spec": { "inputs": { "prompt": "p", "model": "m" } } });
        let mut unset = base.clone();
        put_harness(&mut unset, None, None, None);
        assert_eq!(unset, base);
        let h: serde_yaml::Value = serde_yaml::from_str("{ loop: { detect: true } }").unwrap();
        let mut set = base.clone();
        put_harness(&mut set, Some(&h), None, None);
        assert_eq!(
            set["spec"]["inputs"]["harness"],
            json!({ "loop": { "detect": true } })
        );
        assert_eq!(set["spec"]["inputs"]["prompt"], json!("p"));
    }

    #[test]
    fn the_profile_is_sent_on_every_chat_beside_step_switches() {
        let base = json!({ "spec": { "inputs": { "prompt": "p" } } });
        let mut b = base.clone();
        put_harness(&mut b, None, Some("open-small"), None);
        assert_eq!(
            b["spec"]["inputs"]["harness"],
            json!({ "profile": "open-small" })
        );
        let h: serde_yaml::Value = serde_yaml::from_str("{ loop: { detect: true } }").unwrap();
        let mut b = base.clone();
        put_harness(&mut b, Some(&h), Some("open-small"), None);
        assert_eq!(
            b["spec"]["inputs"]["harness"],
            json!({ "loop": { "detect": true }, "profile": "open-small" })
        );
        let own: serde_yaml::Value = serde_yaml::from_str("{ profile: base }").unwrap();
        let mut b = base;
        put_harness(&mut b, Some(&own), Some("open-small"), None);
        assert_eq!(b["spec"]["inputs"]["harness"], json!({ "profile": "base" }));
    }

    #[test]
    fn grid_scenario_switch_wins_and_marks_the_row() {
        let base = json!({ "spec": { "inputs": {} } });
        let g = ("loop.detect".to_string(), json!(false));
        let mut b = base.clone();
        assert!(!put_harness(&mut b, None, None, Some(&g)));
        assert_eq!(
            b["spec"]["inputs"]["harness"],
            json!({ "loop": { "detect": false } })
        );
        let h: serde_yaml::Value = serde_yaml::from_str("{ loop: { jobMode: long } }").unwrap();
        let mut b = base.clone();
        assert!(!put_harness(&mut b, Some(&h), Some("base"), Some(&g)));
        assert_eq!(
            b["spec"]["inputs"]["harness"],
            json!({ "loop": { "jobMode": "long", "detect": false }, "profile": "base" })
        );
        let own: serde_yaml::Value = serde_yaml::from_str("{ loop: { detect: true } }").unwrap();
        let mut b = base;
        assert!(put_harness(&mut b, Some(&own), None, Some(&g)));
        assert_eq!(
            b["spec"]["inputs"]["harness"],
            json!({ "loop": { "detect": true } })
        );
    }

    #[test]
    fn decision_bodies() {
        let b = decide_body("r", "HITL_DECISION_REJECTED", None, false);
        assert_eq!(b["rejectionReason"], "denied by scenario");
        assert!(b.get("remember").is_none());
        let b = decide_body("r", "HITL_DECISION_REJECTED", None, true);
        assert_eq!(b["remember"], "REMEMBER_ALWAYS_DENY");
        assert!(b.get("rejectionReason").is_none());
        let b = decide_body("r", "HITL_DECISION_APPROVED", None, false);
        assert!(b.get("rejectionReason").is_none());
    }

    #[test]
    fn receipt_fields_match_a_canned_body() {
        let body = json!({"receipt":{"toolCalls":{"counts":{"denied":1},"lines":[{"tool":"write_file"}]},
            "model":[{"name":"mock-model"}],"note":"all good"},"signature":{"keyId":"k"}});
        let f = |y: &str| -> std::collections::BTreeMap<String, serde_yaml::Value> {
            serde_yaml::from_str(y).unwrap()
        };
        assert!(field_problems(&body, &f("receipt.toolCalls.lines.0.tool: write_file\nreceipt.model.0.name: mock-model\nreceipt.note: { contains: good }\nreceipt.toolCalls.counts.denied: 1")).is_empty());
        let bad = field_problems(
            &body,
            &f("receipt.toolCalls.lines.0.tool: read_file\nreceipt.nope: 1"),
        );
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert!(bad.iter().any(|b| b.contains("absent")), "{bad:?}");
    }

    #[test]
    fn absent_and_present_matchers() {
        let body = json!({"a":{"b":1,"n":null},"s":"x"});
        let f = |y: &str| -> std::collections::BTreeMap<String, serde_yaml::Value> {
            serde_yaml::from_str(y).unwrap()
        };
        assert!(field_problems(&body, &f("a.b: { present: true }\na.c: { absent: true }\na.n: { absent: true }\ns: { present: true }")).is_empty());
        assert_eq!(field_problems(&body, &f("a.b: { absent: true }")).len(), 1);
        assert_eq!(field_problems(&body, &f("a.c: { present: true }")).len(), 1);
        assert!(field_problems(&body, &f("a.c: { present: false }")).is_empty());
        // Event/claim matching shares the matcher.
        let claims = json!({"stepId":"c"});
        let mut m = std::collections::BTreeMap::new();
        m.insert(
            "other".to_string(),
            serde_yaml::from_str("{ absent: true }").unwrap(),
        );
        assert!(claims_match(&claims, None, Some("c"), &m));
    }

    #[test]
    fn tamper_changes_one_byte_inside_the_receipt_only() {
        let body = json!({"receipt":{"n":1,"id":"abc"},"signature":{"sig":"zzz"}});
        let t = tamper_receipt(&body).unwrap();
        assert_eq!(t["signature"], body["signature"]);
        assert_ne!(t["receipt"], body["receipt"]);
        assert_eq!(t["receipt"]["id"], "abx");
        assert!(tamper_receipt(&json!({"receipt":{"n":1}})).is_none());
    }

    #[cfg(unix)]
    fn stub(dir: &std::path::Path, body: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("vam");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.to_string_lossy().into_owned()
    }

    #[cfg(unix)]
    #[test]
    fn verify_passes_and_tamper_is_detected() {
        let d = tempfile::tempdir().unwrap();
        let ok = stub(d.path(), "echo verified; exit 0");
        let (good, out) = run_cli(Some(&ok), &["receipt", "verify", "f"]).unwrap();
        assert!(verify_verdict(false, good, &out).is_ok());
        assert!(
            verify_verdict(true, good, &out).is_err(),
            "pass on tamper is wrong"
        );
        let sig = stub(d.path(), "echo 'bad Signature' >&2; exit 3");
        let (good, out) = run_cli(Some(&sig), &["receipt", "verify", "f"]).unwrap();
        assert!(verify_verdict(true, good, &out).is_ok());
        assert!(verify_verdict(false, good, &out).is_err());
        let other = stub(d.path(), "echo boom >&2; exit 1");
        let (good, out) = run_cli(Some(&other), &[]).unwrap();
        assert!(verify_verdict(true, good, &out)
            .unwrap_err()
            .contains("signature"));
    }

    #[test]
    fn a_missing_cli_is_env() {
        for cli in [None, Some(""), Some("/nonexistent/vam")] {
            let e = run_cli(cli, &["receipt", "verify"]).unwrap_err();
            assert_eq!(e.class, Class::Env);
        }
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("300ms"), Some(Duration::from_millis(300)));
        assert_eq!(parse_duration("2m"), Some(Duration::from_secs(120)));
        assert_eq!(parse_duration("45s"), Some(Duration::from_secs(45)));
        assert_eq!(parse_duration("x"), None);
    }

    #[test]
    fn step_words() {
        let s = json!({"stepId":"c","state":"STEP_STATE_SUCCESS","outcome":"go"});
        assert!(step_matches("decided", &s) && step_matches("succeeded", &s));
        assert!(!step_matches("waiting", &s));
        assert!(step_matches(
            "waiting",
            &json!({"state":"STEP_STATE_PAUSED"})
        ));
    }

    #[test]
    fn a_scenario_whose_mock_calls_page_publish_has_its_pages_deleted_at_teardown() {
        let scenario = |mock: &str| -> Scenario {
            serde_yaml::from_str(&format!(
                "id: x\ntitle: x\ntags: [chat]\nneeds: process\nwhen: []\nthen: []\nstatus: active\nmock:\n{mock}"
            ))
            .unwrap()
        };
        let publishes = scenario(
            "  - when: { step: p }\n    reply: { toolCall: { name: page_publish, args: { path: a/page.json, kind: app } } }\n",
        );
        assert!(mock_publishes_pages(&publishes));
        let writes = scenario(
            "  - when: { step: w }\n    reply: { toolCall: { name: write_file, args: { path: a.txt } } }\n",
        );
        assert!(!mock_publishes_pages(&writes));
        assert!(!mock_publishes_pages(&scenario("  []\n")));
    }

    #[test]
    fn identity_names_fit_vamd_and_secrets_do_not_print() {
        assert_eq!(
            identity_name("org-member-s-ab12", "org-member", "ab12"),
            "org-member-s-ab12"
        );
        let long = format!("org-member-{}-ab12cd", "x".repeat(60));
        let n = identity_name(&long, "org-member", "ab12cd");
        assert!(
            n.len() <= 64 && n.ends_with("-ab12cd") && n.starts_with("org-member-"),
            "{n}"
        );
        assert_eq!(n, identity_name(&long, "org-member", "ab12cd"), "stable");
        assert_eq!(format!("{:?}", Secret("hunter2".into())), "<redacted>");
        let (a, b) = (secret_hex(24), secret_hex(24));
        assert_eq!((a.len(), b.len()), (48, 48));
        assert_ne!(a, b, "random per call");
    }

    #[test]
    fn claims_match_tool_step_and_exact_paths() {
        let c = json!({"targetToolName":"write_file","stepId":"confirm","alwaysOffered":true,
            "requestedArgs":{"options":["go","stop"]}});
        let none = Default::default();
        assert!(claims_match(&c, Some("write_file"), None, &none));
        assert!(!claims_match(&c, Some("read_file"), None, &none));
        assert!(claims_match(&c, None, Some("confirm"), &none));
        assert!(!claims_match(&c, None, Some("other"), &none));
        assert!(claims_match(
            &c,
            None,
            None,
            &fields(&[("requestedArgs.options.1", "stop")])
        ));
        assert!(!claims_match(
            &c,
            None,
            None,
            &fields(&[("requestedargs.options.1", "stop")])
        ));
    }

    fn yaml(s: &str) -> serde_yaml::Value {
        serde_yaml::from_str(s).unwrap()
    }

    fn fields(pairs: &[(&str, &str)]) -> std::collections::BTreeMap<String, serde_yaml::Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), yaml(v)))
            .collect()
    }

    fn inference_event() -> Value {
        json!({"eventType":"vam.v1.inference.completed",
            "payload":"{\"data\":{\"outcomePreview\":\"Hello from the mock.\",\"n\":3,\"list\":[{\"a\":\"x\"}]}}"})
    }

    #[test]
    fn fields_match_an_exact_key_path_and_an_exact_value() {
        let ev = inference_event();
        let m = |pairs: &[(&str, &str)]| {
            event_matches(&ev, "inference.completed", None, &fields(pairs))
        };
        assert!(m(&[("data.outcomePreview", "Hello from the mock.")]));
        assert!(m(&[("data.n", "3")]));
        assert!(
            m(&[("data.list.0.a", "x")]),
            "numeric segment indexes an array"
        );
        // a key that exists only deeper does not match at the top level
        assert!(!m(&[("outcomePreview", "Hello from the mock.")]));
        // no case or underscore folding
        assert!(!m(&[("data.outcome_preview", "Hello from the mock.")]));
        assert!(!m(&[("data.OutcomePreview", "Hello from the mock.")]));
        // a substring is not a match by default
        assert!(!m(&[("data.outcomePreview", "Hello")]));
        assert!(!m(&[("data.outcomePreview", "hello from the mock.")]));
        // a missing path, a path through a scalar and a wrong type are clean misses
        assert!(!m(&[("data.nope", "x")]));
        assert!(!m(&[("data.n.x", "3")]));
        assert!(!m(&[("data.n", "\"3\"")]));
        assert!(!m(&[("data.list.9.a", "x")]));
    }

    #[test]
    fn contains_is_the_explicit_substring_form() {
        let ev = inference_event();
        let m = |y: &str| {
            let mut f = std::collections::BTreeMap::new();
            f.insert("data.outcomePreview".to_string(), yaml(y));
            event_matches(&ev, "inference.completed", None, &f)
        };
        assert!(m("{contains: Hello}"));
        assert!(m("{contains: the mock}"));
        assert!(!m("{contains: goodbye}"));
        assert!(!m("{contains: 3}"), "contains needs a string");
        assert!(!m("{contains: Hello, other: 1}"), "only the one-key form");
        // contains on a non-string value never matches
        let mut f = std::collections::BTreeMap::new();
        f.insert("data.n".to_string(), yaml("{contains: 3}"));
        assert!(!event_matches(&ev, "inference.completed", None, &f));
    }

    #[test]
    fn event_name_and_tool_are_matched_exactly() {
        let ev = inference_event();
        assert!(!event_matches(
            &ev,
            "tool.failed",
            None,
            &Default::default()
        ));
        let tf =
            json!({"eventType":"vam.v1.tool.failed","payload":"{\"tool_name\":\"read_file\"}"});
        assert!(event_matches(
            &tf,
            "tool.failed",
            Some("read_file"),
            &Default::default()
        ));
        assert!(!event_matches(
            &tf,
            "tool.failed",
            Some("write_file"),
            &Default::default()
        ));
        // the tool name is a top-level key, not searched for at depth
        let deep = json!({"eventType":"vam.v1.tool.failed","payload":"{\"x\":{\"tool_name\":\"read_file\"}}"});
        assert!(!event_matches(
            &deep,
            "tool.failed",
            Some("read_file"),
            &Default::default()
        ));
    }

    fn reply(status: u16) -> Reply {
        Reply {
            status,
            body: String::new(),
        }
    }

    #[test]
    fn a_pending_receipt_is_asked_for_again_until_it_is_served() {
        let mut answers = vec![200u16, 409, 409];
        let mut calls = 0;
        let r = poll_while_pending::<()>(
            || {
                calls += 1;
                Ok(reply(answers.pop().unwrap()))
            },
            Duration::from_secs(5),
            Duration::from_millis(1),
            Instant::now() + Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!((r.status, calls), (200, 3));
    }

    #[test]
    fn a_receipt_that_stays_pending_ends_with_the_last_answer_at_the_budget() {
        let mut calls = 0;
        let r = poll_while_pending::<()>(
            || {
                calls += 1;
                Ok(reply(409))
            },
            Duration::from_millis(30),
            Duration::from_millis(5),
            Instant::now() + Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(r.status, 409);
        assert!(calls > 1, "{calls}");
    }

    #[test]
    fn other_answers_are_not_retried() {
        let mut calls = 0;
        let r = poll_while_pending::<()>(
            || {
                calls += 1;
                Ok(reply(404))
            },
            Duration::from_secs(5),
            Duration::from_millis(1),
            Instant::now() + Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!((r.status, calls), (404, 1));
    }
}
