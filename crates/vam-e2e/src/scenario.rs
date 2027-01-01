//! The scenario file format (`e2e/scenarios/<id>.yaml`).

use serde::Deserialize;
use std::collections::BTreeMap;

/// Area tags (design §3). Tags are areas, never phases.
pub const TAGS: &[&str] = &[
    "chat",
    "approval",
    "gate",
    "playbook",
    "release",
    "permissions",
    "workspace",
    "members",
    "egress",
    "web",
    "context",
    "triggers",
    "schedule",
    "delegation",
    "notifications",
    "connectors",
    "apps",
    "slow",
];

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scenario {
    pub id: String,
    pub title: String,
    /// Optional prose: what the scenario proves and how.
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub needs: Needs,
    #[serde(default)]
    pub given: Vec<Given>,
    pub when: Vec<Step>,
    #[serde(default)]
    pub then: Vec<Step>,
    #[serde(default)]
    pub guards: Vec<String>,
    /// Inline mock rules, kept raw. `check` loads them as `vam_inference` mock rules.
    #[serde(default)]
    pub mock: Vec<serde_yaml::Value>,
    /// A benchmark task: `vam-e2e run --bench` runs this scenario k times (H-0.9).
    pub model: Option<ModelBlock>,
    pub status: Status,
    pub expect_fail: Option<ExpectFail>,
    /// `nodeEnv: { VAMD_VM_MAX: 2x1024 }`: environment variables this scenario needs the node to
    /// start with, laid over the lane's own. The runner restarts vamd with them before the
    /// scenario's `given`, and back without them before the next scenario that names none.
    /// Names start with `VAMD_` or `VAM_`; `check` refuses any other.
    #[serde(default)]
    pub node_env: std::collections::BTreeMap<String, String>,
    /// `onlyNamed: true`: run only when `--scenarios` names it: never by `--all`, `--smoke`,
    /// `--tags` or the microVM lane's own selection. When named it runs on either lane.
    #[serde(default)]
    pub only_named: bool,
}

/// The `model` block of a benchmark task. The trial passes when every `then` holds.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelBlock {
    /// The task's name in the pinned task set.
    pub task: String,
    /// The task-set version the task belongs to (`e2e/task-sets.yaml`).
    pub version: String,
    /// Trials per model (docs: runtime/benchmark-results; default 5).
    #[serde(default = "default_k")]
    pub k: u32,
    /// Only `on` exists until `machine off` does.
    #[serde(default = "default_modes")]
    pub modes: Vec<String>,
    /// Per-trial timeout (300ms, 45s, 10m); the scenario budget when omitted.
    pub timeout: Option<String>,
    /// The catalog model a real run uses; `--mock` uses `mock-model` and the `mock` block.
    pub endpoint: Option<String>,
    /// The one right route of a route task (`vam_spec::triage::ROUTES`); the bench scores the
    /// first pick against it. Optional: a block without it is scored as before.
    pub route: Option<String>,
    /// The task's money guards: a paid run of it can't start without them (FA-R430).
    pub money: Option<crate::bench::Money>,
}

impl ModelBlock {
    /// Why `route` is not one of the six routes, `None` when it is one or is not set.
    pub fn route_error(&self) -> Option<String> {
        let r = self.route.as_deref()?;
        if vam_spec::triage::ROUTES.contains(&r) {
            None
        } else {
            Some(format!(
                "`route` must be one of {}, not `{r}`",
                vam_spec::triage::ROUTES.join(", ")
            ))
        }
    }
}

fn default_k() -> u32 {
    5
}

fn default_modes() -> Vec<String> {
    vec!["on".into()]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Needs {
    Process,
    Firecracker,
    Ui,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pending,
    Active,
    Retired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    Product,
    Scenario,
    Harness,
    Env,
}

/// Where a `pending` scenario is expected to fail: `when.N` or `then.N` (0-based), or `given`
/// (building the world: an `org` piece's user is refused).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExpectFail {
    pub step: String,
    pub class: Class,
}

impl ExpectFail {
    /// `(section, index)` of the step, `None` when malformed.
    pub fn position(&self) -> Option<(&str, usize)> {
        if self.step == "given" {
            return Some(("given", 0));
        }
        let (sec, idx) = self.step.split_once('.')?;
        if sec != "when" && sec != "then" {
            return None;
        }
        Some((sec, idx.parse().ok()?))
    }
}

/// A piece named in `given`, optionally under an alias (`agent-with-builtins` twice).
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Given {
    Name(String),
    Aliased(AliasedGiven),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AliasedGiven {
    pub piece: String,
    #[serde(rename = "as")]
    pub alias: String,
}

impl Given {
    pub fn piece(&self) -> &str {
        match self {
            Given::Name(n) => n,
            Given::Aliased(a) => &a.piece,
        }
    }
    pub fn alias(&self) -> &str {
        match self {
            Given::Name(n) => n,
            Given::Aliased(a) => &a.alias,
        }
    }
}

/// One step. Exactly one key per step.
// Public type; boxing the variants would change every constructor and match.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Step {
    Chat(Chat),
    Expect(Expect),
    /// `approve: latest`, or `approve: {always, refused, as}`
    Approve(Decide),
    /// `deny: latest`, or `deny: {always, refused, as}`
    Deny(Decide),
    DecideGate(DecideGate),
    /// `submit: { gate, response, as, refused }`: SUBMITTED with a response on the newest pending
    /// gate with that step id (test-only; a background review is sent back this way).
    Submit(Submit),
    StartPlaybook(StartPlaybook),
    /// `stop-session: {}`: terminates the session of the latest run (of `agent`, when given)
    /// and waits for the run to end. Pairs with `chat { wait: false }` to stop a running task.
    StopSession(Reserved),
    /// `restart-vamd: { nodeEnv }`: kills vamd and starts it again on the same port and state,
    /// then waits until it is healthy; durable state must survive. `nodeEnv` changes settings from
    /// here to the end of the scenario, laid over the scenario's own `nodeEnv`.
    RestartVamd(RestartVamd),
    /// `sleep: { secs }`: waits that long (1 to 60), for a timer on the node (an idle sweep).
    Sleep(Sleep),
    /// `thread-context: { fail }`: while `true`, the node cannot stage a thread's past for a run
    /// (a marker file in its state dir, read only by a `process-guest` build). The runner removes
    /// it when the scenario ends.
    ThreadContext(ThreadContext),
    /// `verify-receipt: { tamper, pack, file, trustedKeys }`: runs the built `vam` (`VAM_E2E_CLI`) offline over the
    /// latest run's receipt, or over its evidence pack with `pack: true`.
    VerifyReceipt(VerifyReceipt),
    /// `send: { text, mode, refused, as }`: a message to the running task (steer) or the next one (queue).
    Send(crate::engine::steer::Send),
    /// `stop: { refused }`: ends the latest run through its stop route and waits for it to end.
    Stop(crate::engine::steer::Stop),
    /// `answer: { response, refused, as }`: answers the latest pending question.
    Answer(crate::engine::steer::Answer),
    /// `decide-together: { option, answer, as }`: the pending gate and the pending question are
    /// decided in parallel.
    DecideTogether(crate::engine::steer::DecideTogether),
    /// `kill-guest: {}`: SIGKILLs the latest run's guest (a crash, never a stop).
    KillGuest(crate::engine::effects::KillGuest),
    /// `remove-snapshot: {}`: removes the parked run's snapshot folder under the node's drive9
    /// `suspend/` (fails as `product` when the run left none).
    RemoveSnapshot(crate::engine::effects::RemoveSnapshot),
    /// `damage-app-data: {}`: flips the first 4 KiB of the history file of the app pressed last
    /// (fails as `product` when the node has none).
    DamageAppData(crate::engine::effects::DamageAppData),
    /// `clean-up-after: { days: N }`: stops vamd, adds N days to the time it counted, starts it
    /// and waits (up to 90 s) for a finished pass of the app data clean-up.
    CleanUpAfter(crate::engine::cleanup::CleanUpAfter),
    /// `node-files-lack: { text }`: no file of the node holds the text: not its database, and
    /// none below its drive9 and snapshot folders. With `present: true` one must.
    NodeFilesLack(crate::engine::cleanup::NodeFilesLack),
    /// `broker-files-lack: { broker, text }`: no file in the state folder of that broker holds the
    /// text; `within` waits for it, `present: true` turns it round.
    BrokerFilesLack(crate::engine::cleanup::BrokerFilesLack),
    /// `space-of-app: { space, app, ref }`: stops vamd, makes a personal Space the shared App's
    /// Space of that ref, starts vamd.
    SpaceOfApp(crate::engine::cleanup::SpaceOfApp),
    /// `place-of-app: { page, as }`: reads the `spaceId` of the app's own place from the node's
    /// database and keeps it as `{{<as>}}`. No column or no such place is `product`.
    PlaceOfApp(crate::engine::cleanup::PlaceOfApp),
    /// `copies-key: { as }`: the runner makes a recovery key for copies of app data and stores its
    /// check code; `{{<as>}}` is the public half.
    CopiesKey(crate::engine::copies::CopiesKey),
    /// `copies-settings: { key, off, startOver, storage, status, fields }`: `PUT /v1/node/copies` as
    /// the operator, with the runner's pretend storage.
    CopiesSettings(crate::engine::copies::CopiesSettings),
    /// `copies-storage: { answers | another-machine | taken-over }`: what the pretend storage does,
    /// or what another machine writes there.
    CopiesStorage(crate::engine::copies::CopiesStorage),
    /// `empty-machine: { admin }`: an empty data folder beside the node's own, for a `restore`.
    EmptyMachine(crate::engine::restoring::EmptyMachine),
    /// `restore: { key, on, check, answers, exit, contains, absent }`: `vamd --restore`, typed into a
    /// terminal.
    Restore(crate::engine::restoring::Restore),
    /// `use-machine: { which }`: later steps talk to the restored machine, or to the first again.
    UseMachine(crate::engine::restoring::UseMachine),
    /// `suspend-dir-empty: {}`: the node's drive9 `suspend/` holds no folder (waits up to 20 s).
    SuspendDirEmpty(crate::engine::effects::SuspendDirEmpty),
    /// `wait-suspended: {}`: waits (up to 90 s) until a snapshot folder under the node's drive9
    /// `suspend/` is sealed (fails as `product` when none is).
    WaitSuspended(crate::engine::effects::WaitSuspended),
    /// `wait-pool: {}`: waits (up to 90 s) until the node's warm pool holds a VM (fails as
    /// `product` when it never does).
    WaitPool(crate::engine::effects::WaitPool),
    /// `flood: { as, path, count, method, body }`: `count` quick requests (GET unless `method`) of `path` with one identity's key.
    Flood(Flood),
    /// `together: { as, requests: [{ method, path, body, status, fields }], oneOf }`: 2 to 8
    /// different requests sent at once, each judged; exactly one answer has the `oneOf` fields.
    Together(crate::engine::steer::Together),
    /// `set-node: { allowedModels, defaultModel, defaultGateway, documentReaderModel }`: the node's model settings for this scenario
    /// (`PUT /v1/node/allowed-models`); the runner restores its own at the next scenario.
    SetNode(SetNode),
    /// `fire-trigger: { key, times, kind, label }`: the test broker fires its grant.
    FireTrigger(crate::engine::triggers::FireTrigger),
    /// `revoke-grant: { via }`: the user revokes the latest grant.
    RevokeGrant(crate::engine::triggers::RevokeGrant),
    /// `bearer-request: { method, path, token, status }`: one request with the grant as bearer.
    BearerRequest(crate::engine::triggers::BearerRequest),
    /// `create-space: { label, agent }`: a new Space; later chats go into it.
    CreateSpace(crate::engine::triggers::CreateSpace),
    /// `rename-space: { label }`: renames the Space in place.
    RenameSpace(crate::engine::triggers::RenameSpace),
    /// `rename-thread: { label }`: renames the latest run's thread in place.
    RenameThread(crate::engine::triggers::RenameThread),
    /// `wait-scheduled-run: { within, label }`: waits for a run the schedule broker started.
    WaitScheduledRun(crate::engine::schedule::WaitScheduledRun),
    /// `wait-run: { agent, within, label }`: follows the first run of an agent piece that vamd
    /// started on its own (a delegated child, or a report on the asking agent).
    WaitRun(crate::engine::delegation::WaitRun),
    /// `stream-open: { name, as, lastEventId, after, status }`: opens `GET /v1/stream` in the background.
    StreamOpen(crate::engine::stream::StreamOpen),
    /// `stream-expect: { name, event, fields, count, absent, within, remember }`: waits for frames.
    StreamExpect(crate::engine::stream::StreamExpect),
    /// `stream-text: { name, run, reply, equals | startsWith | absent, before, minPieces, spread,
    /// within }`: joins the live answer pieces (`reply.delta`) and checks the text.
    StreamText(crate::engine::stream::StreamText),
    /// `stream-close: { name }`: drops the connection.
    StreamClose(crate::engine::stream::StreamClose),
    /// `voice-live: { as, signIn, status, seconds, send, end, messages, code }`: one live speech
    /// connection.
    VoiceLive(crate::engine::voice_live::VoiceLive),
    /// `voice-live-end: { name, end, messages, code }`: ends a held one.
    VoiceLiveEnd(crate::engine::voice_live::VoiceLiveEnd),
    /// `stop-broker: { broker }`: stops a broker process (default the schedule broker).
    StopBroker(crate::engine::schedule::BrokerStep),
    /// `start-broker: {}`: starts it again with the same dir and sockets.
    StartBroker(crate::engine::schedule::BrokerStep),
    /// `notification-mark: { action, kind, as, of, status, refused, contains }`: marks a notification read or acted.
    NotificationMark(crate::engine::notifications::Mark),
    /// `node-notify: { slack: { botToken, appToken }, appUrl }`: enables Slack for the node.
    NodeNotify(crate::engine::channels::NodeNotify),
    /// `link-contact: { channel, account, as, verify }`: adds a contact and confirms it from the account.
    LinkContact(crate::engine::channels::LinkContact),
    /// `unlink-contact: { channel, as }`.
    UnlinkContact(crate::engine::channels::UnlinkContact),
    /// `notify-prefs: { quietHours, always, as }`.
    NotifyPrefs(crate::engine::channels::NotifyPrefs),
    /// `channel-click: { account, message, action, handle, via-socket, status }`.
    ChannelClick(crate::engine::channels::ChannelClick),
    /// `connector-node: { id, enabled, consent: { tenant }, as, refused }`: `PUT /v1/connectors/{id}/node`.
    ConnectorNode(crate::engine::connectors::ConnectorNode),
    /// `connector-connect: { id, url, piece, tenant, upn, as, refused }`: connects as the app would.
    ConnectorConnect(crate::engine::connectors::ConnectorConnect),
    /// `api-call: { method, path, as, refused, contains, absent }`: one GET or DELETE as an identity.
    ApiCall(crate::engine::connectors::ApiCallStep),
    /// `connector-check: { id, as }`: `POST /v1/connectors/{id}/connection/check`.
    ConnectorCheck(crate::engine::connectors::ConnectorCheck),
    /// `publish-skill: { piece, refused, contains }`: publishes and releases a `deferred` skill piece.
    PublishSkill(PublishSkill),
    /// `mock-provider: { piece, revoke }`: acts on a runner-hosted mock provider.
    MockProvider(crate::engine::connectors::MockProviderStep),
    /// `cli: { args, root, exit, contains, absent }`: runs the built `vam` (`VAM_E2E_CLI`) on a
    /// scratch copy of a fixture tree, with no host and no key, and judges its exit and output.
    Cli(CliStep),
    /// `node-script: { script, as, ownerAs, args, exit, contains, absent }`: runs a Node script of
    /// the repo (an SDK scenario script) against the runner's vamd with an App key.
    NodeScript(NodeScript),
    /// `edit-agent-draft: { piece, set }`: changes paths of the piece's draft.
    EditAgentDraft(crate::engine::outcomes::EditAgentDraft),
    /// `release-agent: { piece, version, refused }`: releases the draft as a version.
    ReleaseAgent(crate::engine::outcomes::ReleaseAgent),
    /// `git-tag: { piece, tag, move, overlay }`: adds or moves a tag in a marketplace repo.
    GitTag(crate::engine::marketplace::GitTag),
    /// `marketplace-add: { piece, as, refused, contains }`: `POST /v1/marketplaces`.
    MarketplaceAdd(crate::engine::marketplace::MarketplaceAdd),
    /// `git-key: { piece }`: the repository stops taking its key and takes a new one.
    GitKey(crate::engine::marketplace::GitKey),
    /// `marketplace-put: { marketplace, key, enabled, as, refused, contains }`:
    /// `PUT /v1/marketplaces/{id}`.
    MarketplacePut(crate::engine::marketplace::MarketplacePut),
    /// `marketplace-refresh: { marketplace, as, refused }`: `POST /v1/marketplaces/{id}/refresh`.
    MarketplaceRefresh(crate::engine::marketplace::MarketplaceAct),
    /// `marketplace-install: { marketplace, listing, as, refused, contains }`.
    MarketplaceInstall(crate::engine::marketplace::MarketplaceAct),
    /// `marketplace-update: { marketplace, listing, as, refused }`.
    MarketplaceUpdate(crate::engine::marketplace::MarketplaceAct),
    /// `catalog-write: { kind, urn, action, as, refused }`: a write to an (installed) artifact.
    CatalogWrite(crate::engine::marketplace::CatalogWrite),
    /// `login: { as, password, refused }`: `POST /v1/login` as an `org` identity.
    Login(crate::engine::identity::Login),
    /// `change-password: { as, via, current, new, idempotencyKey, status, contains }`:
    /// `POST /v1/me/password` with the identity's session or key.
    ChangePassword(crate::engine::identity::ChangePassword),
    /// `identity-request: { as, credential, method, path, status, fields }`: one request with one
    /// of the identity's credentials, judged by status and, when given, body fields.
    IdentityRequest(crate::engine::identity::IdentityRequest),
    /// `put-draft: { piece, as, status, contains }`: PUTs a `playbook` or `agent` piece's body as an
    /// identity, under a name unique to that identity, judged by status.
    PutDraft(crate::engine::identity::PutDraft),
    /// `set-role: { as, role }`: promotes (`publisher`) or demotes (`member`) an `org` identity as the
    /// bootstrap key, through `/v1/users/{id}/publish-grant`.
    SetRole(crate::engine::identity::SetRole),
    /// `create-user: { as, username, userId, status, contains }`: `POST /v1/users` with a fresh
    /// password, as an `org` identity or the bootstrap key.
    CreateUser(crate::engine::identity::CreateUser),
    /// `fix: { from: latest-denial, as, tool, decision, status, contains, fields }`: answers the
    /// card of the latest run's latest denial, `POST /v1/change-requests/{decisionRef}/decide`.
    Fix(crate::engine::fixes::Fix),
}

/// A `cli` step. `{{root}}` (the scratch tree) and `{{vamd}}` (the built `vamd`) are replaced in
/// `args` and in `contains` and `absent`; so are `{{urn:<piece>}}`, `{{urn:<piece>:<as>}}`,
/// `{<alias>.userId}` and `{<alias>.username}` (in `matches` too).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CliStep {
    /// The arguments after `vam`.
    pub args: Vec<String>,
    /// The tree the command runs against.
    pub root: CliRoot,
    /// `ok` (exit 0) or `fail` (non-zero exit). Optional with `exitCode` (then `fail`, or `ok`
    /// for code 0); otherwise `check` refuses a step without it.
    pub exit: Option<CliExit>,
    /// The exact exit status (0 to 255).
    pub exit_code: Option<u8>,
    /// Text the combined stdout and stderr must contain.
    #[serde(default)]
    pub contains: Vec<String>,
    /// Text that must appear in no output and in no file under the scratch tree.
    #[serde(default)]
    pub absent: Vec<String>,
    /// Text that must appear in no file under the scratch tree (the output may show it).
    #[serde(default)]
    pub absent_in_files: Vec<String>,
    /// The tree is byte-for-byte what it was before the command ran.
    #[serde(default)]
    pub unchanged: bool,
    /// The output holds a line `<prefix><secret>`; the secret is kept (never printed) for
    /// `{{secret}}` in later `contains`, `absent` and `absentInFiles` of this and later steps.
    pub capture: Option<String>,
    /// The program: `vam` (default), `vamd`, `vam-web-broker`, `vam-schedule-broker`,
    /// `vam-notify-broker` or `vam-memory-broker`, from the paths `scripts/e2e/run.sh` exports.
    #[serde(default)]
    pub bin: CliBin,
    /// `root`: run in the scratch tree instead of the harness directory.
    pub cwd: Option<String>,
    /// Regular expressions the combined output must match (each over the whole trimmed output;
    /// use `^` and `$` per line with `(?m)`).
    #[serde(default)]
    pub matches: Vec<String>,
    /// Keep the word after `after` in the output as `{{<as>}}` for later steps (may be printed).
    pub remember: Option<CliRemember>,
    /// An `org` piece of `given`: the step gets `--host`, `--token` and `VAM_CA_FILE` as that
    /// identity.
    #[serde(rename = "as")]
    pub as_: Option<String>,
    /// Seconds before the command is killed (default 30); a hang is `product`.
    pub timeout: Option<u64>,
    /// A path in the tree: run a copy of `vam` placed there.
    pub copy_cli: Option<String>,
    /// `tree`: `HOME` is the scratch tree itself (default: a directory beside it).
    pub home: Option<String>,
    /// Extra environment variables for the command (the environment is otherwise only `PATH` and
    /// `HOME`). `{{root}}` and `{{url:<release-server alias>}}` are replaced in the values.
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    /// A path in the tree: run the file already there (no copy of the built program), so a step
    /// can run a binary that an earlier step replaced.
    pub exec: Option<String>,
    /// After the step, a `release-server` piece has answered exactly this many requests.
    pub requests: Option<CliRequests>,
    /// Built programs (`vam-web-broker`, `vam-schedule-broker`, `vam-notify-broker`, `vam-memory-broker`) copied into
    /// the directory of `copyCli`, beside the copied `vam`.
    #[serde(default)]
    pub copy_bins: Vec<String>,
    /// Broker ids the command may register on the node; the runner deletes them at cleanup.
    #[serde(default)]
    pub cleanup_brokers: Vec<String>,
    /// Assertions on files in the tree, by path.
    #[serde(default)]
    pub files: std::collections::BTreeMap<String, CliFile>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CliRemember {
    #[serde(rename = "as")]
    pub as_: String,
    pub after: String,
}

/// How many requests a `release-server` piece has answered so far.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CliRequests {
    pub piece: String,
    pub count: usize,
}

/// What a `cli` step asserts on one file under the tree.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CliFile {
    pub contains: Option<String>,
    pub absent: Option<String>,
    /// `contains` occurs exactly this many times.
    pub count: Option<usize>,
    /// The file exists (`true`) or does not (`false`).
    pub exists: Option<bool>,
    /// The file's bytes are what they were before the step.
    #[serde(default)]
    pub unchanged: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub enum CliBin {
    #[default]
    #[serde(rename = "vam")]
    Vam,
    #[serde(rename = "vamd")]
    Vamd,
    #[serde(rename = "vam-web-broker")]
    WebBroker,
    #[serde(rename = "vam-schedule-broker")]
    ScheduleBroker,
    #[serde(rename = "vam-notify-broker")]
    NotifyBroker,
    #[serde(rename = "vam-memory-broker")]
    MemoryBroker,
}

impl CliBin {
    pub fn name(self) -> &'static str {
        match self {
            CliBin::Vam => "vam",
            CliBin::Vamd => "vamd",
            CliBin::WebBroker => "vam-web-broker",
            CliBin::ScheduleBroker => "vam-schedule-broker",
            CliBin::NotifyBroker => "vam-notify-broker",
            CliBin::MemoryBroker => "vam-memory-broker",
        }
    }

    /// The environment variable `run.sh` exports for this program.
    pub fn env_var(self) -> &'static str {
        match self {
            CliBin::Vam => "VAM_E2E_CLI",
            CliBin::Vamd => "VAM_E2E_VAMD",
            CliBin::WebBroker => "VAM_E2E_WEB_BROKER",
            CliBin::ScheduleBroker => "VAM_E2E_SCHEDULE_BROKER",
            CliBin::NotifyBroker => "VAM_E2E_NOTIFY_BROKER",
            CliBin::MemoryBroker => "VAM_E2E_MEMORY_BROKER",
        }
    }
}

/// Where a `cli` step runs: a fresh copy of a fixture directory (`from`, under
/// `e2e/world/fixtures`), or the tree the previous `cli` step left (`same`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CliRoot {
    pub from: Option<String>,
    #[serde(default)]
    pub same: bool,
}

impl CliStep {
    /// The exit the step expects: `exit`, else `fail` with a non-zero `exitCode`, else `ok`.
    pub fn exit_kind(&self) -> CliExit {
        match (self.exit, self.exit_code) {
            (Some(e), _) => e,
            (None, Some(c)) if c != 0 => CliExit::Fail,
            _ => CliExit::Ok,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CliExit {
    #[default]
    Ok,
    Fail,
}

fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum V {
        One(String),
        Many(Vec<String>),
    }
    Ok(match V::deserialize(d)? {
        V::One(s) => vec![s],
        V::Many(v) => v,
    })
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishSkill {
    /// The alias of a `skill` world piece.
    pub piece: String,
    /// Alias of the `org` piece whose identity publishes and releases it; the bootstrap key when
    /// omitted.
    #[serde(rename = "as")]
    pub as_: Option<String>,
    /// `false`: publish the package as a draft only and do not release it.
    #[serde(default = "yes")]
    pub release: bool,
    /// The step passes only when publishing answers 4xx.
    #[serde(default)]
    pub refused: bool,
    /// With `refused`: the answer body contains this text (one string, or a list: all of them).
    #[serde(default, deserialize_with = "one_or_many")]
    pub contains: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyReceipt {
    /// Flip one byte inside the signed `receipt` object; verify must then fail naming the
    /// signature.
    #[serde(default)]
    pub tamper: bool,
    /// Verify the run's evidence pack (`vam evidence verify`) instead of the receipt file.
    #[serde(default)]
    pub pack: bool,
    /// Verify this receipt file (a path from the repo root) instead of the latest run's.
    pub file: Option<String>,
    /// With `file`: a node key list (`vam node keys` output) passed as `--trusted-keys`.
    #[serde(rename = "trustedKeys")]
    pub trusted_keys: Option<String>,
    /// With `pack`: checks on the pack's `ledger.json` (the run's work ledger).
    pub ledger: Option<LedgerCheck>,
}

/// `verify-receipt: { pack: true, ledger: { kinds, lacks } }`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerCheck {
    /// Item kinds that must each appear at least once.
    #[serde(default)]
    pub kinds: Vec<String>,
    /// Text that must not appear anywhere in `ledger.json`.
    #[serde(default)]
    pub lacks: Vec<String>,
}

// serde_yaml 0.9 reads externally tagged enums from `!tag` only, so `Step` maps a one-key
// mapping by hand.
impl<'de> Deserialize<'de> for Step {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let map = BTreeMap::<String, serde_yaml::Value>::deserialize(d)?;
        if map.len() != 1 {
            return Err(D::Error::custom(format!(
                "a step has exactly one key, found {}",
                map.len()
            )));
        }
        let (key, v) = map.into_iter().next().expect("one entry");
        fn val<T: serde::de::DeserializeOwned, E: Error>(v: serde_yaml::Value) -> Result<T, E> {
            serde_yaml::from_value(v).map_err(E::custom)
        }
        Ok(match key.as_str() {
            "chat" => Step::Chat(val(v)?),
            "expect" => Step::Expect(val(v)?),
            "approve" => Step::Approve(val(v)?),
            "publish-skill" => Step::PublishSkill(val(v)?),
            "cli" => Step::Cli(val(v)?),
            "node-script" => Step::NodeScript(val(v)?),
            "deny" => Step::Deny(val(v)?),
            "decide-gate" => Step::DecideGate(val(v)?),
            "submit" => Step::Submit(val(v)?),
            "start-playbook" => Step::StartPlaybook(val(v)?),
            "stop-session" => Step::StopSession(val(v)?),
            "restart-vamd" => Step::RestartVamd(val(v)?),
            "sleep" => Step::Sleep(val(v)?),
            "thread-context" => Step::ThreadContext(val(v)?),
            "verify-receipt" => Step::VerifyReceipt(val(v)?),
            "send" => Step::Send(val(v)?),
            "stop" => Step::Stop(val(v)?),
            "answer" => Step::Answer(val(v)?),
            "decide-together" => Step::DecideTogether(val(v)?),
            "kill-guest" => Step::KillGuest(val(v)?),
            "remove-snapshot" => Step::RemoveSnapshot(val(v)?),
            "damage-app-data" => Step::DamageAppData(val(v)?),
            "clean-up-after" => Step::CleanUpAfter(val(v)?),
            "node-files-lack" => Step::NodeFilesLack(val(v)?),
            "broker-files-lack" => Step::BrokerFilesLack(val(v)?),
            "space-of-app" => Step::SpaceOfApp(val(v)?),
            "place-of-app" => Step::PlaceOfApp(val(v)?),
            "copies-key" => Step::CopiesKey(val(v)?),
            "copies-settings" => Step::CopiesSettings(val(v)?),
            "copies-storage" => Step::CopiesStorage(val(v)?),
            "empty-machine" => Step::EmptyMachine(val(v)?),
            "restore" => Step::Restore(val(v)?),
            "use-machine" => Step::UseMachine(val(v)?),
            "suspend-dir-empty" => Step::SuspendDirEmpty(val(v)?),
            "wait-suspended" => Step::WaitSuspended(val(v)?),
            "wait-pool" => Step::WaitPool(val(v)?),
            "flood" => Step::Flood(val(v)?),
            "together" => Step::Together(val(v)?),
            "set-node" => Step::SetNode(val(v)?),
            "fire-trigger" => Step::FireTrigger(val(v)?),
            "revoke-grant" => Step::RevokeGrant(val(v)?),
            "bearer-request" => Step::BearerRequest(val(v)?),
            "create-space" => Step::CreateSpace(val(v)?),
            "rename-space" => Step::RenameSpace(val(v)?),
            "rename-thread" => Step::RenameThread(val(v)?),
            "wait-scheduled-run" => Step::WaitScheduledRun(val(v)?),
            "wait-run" => Step::WaitRun(val(v)?),
            "stream-open" => Step::StreamOpen(val(v)?),
            "stream-expect" => Step::StreamExpect(val(v)?),
            "stream-text" => Step::StreamText(val(v)?),
            "stream-close" => Step::StreamClose(val(v)?),
            "voice-live" => Step::VoiceLive(val(v)?),
            "voice-live-end" => Step::VoiceLiveEnd(val(v)?),
            "stop-broker" => Step::StopBroker(val(v)?),
            "start-broker" => Step::StartBroker(val(v)?),
            "notification-mark" => Step::NotificationMark(val(v)?),
            "node-notify" => Step::NodeNotify(val(v)?),
            "link-contact" => Step::LinkContact(val(v)?),
            "unlink-contact" => Step::UnlinkContact(val(v)?),
            "notify-prefs" => Step::NotifyPrefs(val(v)?),
            "channel-click" => Step::ChannelClick(val(v)?),
            "connector-node" => Step::ConnectorNode(val(v)?),
            "connector-connect" => Step::ConnectorConnect(val(v)?),
            "connector-check" => Step::ConnectorCheck(val(v)?),
            "api-call" => Step::ApiCall(val(v)?),
            "mock-provider" => Step::MockProvider(val(v)?),
            "edit-agent-draft" => Step::EditAgentDraft(val(v)?),
            "release-agent" => Step::ReleaseAgent(val(v)?),
            "git-tag" => Step::GitTag(val(v)?),
            "marketplace-add" => Step::MarketplaceAdd(val(v)?),
            "git-key" => Step::GitKey(val(v)?),
            "marketplace-put" => Step::MarketplacePut(val(v)?),
            "marketplace-refresh" => Step::MarketplaceRefresh(val(v)?),
            "marketplace-install" => Step::MarketplaceInstall(val(v)?),
            "marketplace-update" => Step::MarketplaceUpdate(val(v)?),
            "catalog-write" => Step::CatalogWrite(val(v)?),
            "login" => Step::Login(val(v)?),
            "change-password" => Step::ChangePassword(val(v)?),
            "identity-request" => Step::IdentityRequest(val(v)?),
            "put-draft" => Step::PutDraft(val(v)?),
            "set-role" => Step::SetRole(val(v)?),
            "create-user" => Step::CreateUser(val(v)?),
            "fix" => Step::Fix(val(v)?),
            other => return Err(D::Error::custom(format!("unknown step `{other}`"))),
        })
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Latest {
    Latest,
}

/// The decision of an `approve` / `deny` step: `latest`, or the map form.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Decide {
    Latest(Latest),
    Opts(DecideOpts),
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecideOpts {
    /// Also save the decision as a rule on the agent's draft (`remember`): "Always allow" on
    /// `approve`, "Always deny" on `deny`.
    #[serde(default)]
    pub always: bool,
    /// The step passes only when vamd answers 4xx and the approval stays pending.
    #[serde(default)]
    pub refused: bool,
    /// Alias of the `org` piece whose identity decides; the run's identity when omitted.
    #[serde(rename = "as")]
    pub as_: Option<String>,
    /// `cli` or `app`: the surface the decision is sent from (the API with no surface header when omitted).
    pub via: Option<crate::engine::notifications::Via>,
    /// On `approve`: decide AMENDED with these argument values (`amendedArgs`).
    pub amend: Option<BTreeMap<String, serde_yaml::Value>>,
    /// Decide the newest pending gate with this step id, across the scenario's runs, instead of
    /// a tool approval: `approve` gives APPROVED and `deny` gives REJECTED. Not with `always`
    /// or `amend`.
    pub gate: Option<String>,
}

impl Decide {
    pub fn opts(&self) -> DecideOpts {
        match self {
            Decide::Latest(_) => DecideOpts::default(),
            Decide::Opts(o) => o.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reserved {
    pub agent: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestartVamd {
    pub agent: Option<String>,
    #[serde(default)]
    pub node_env: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThreadMode {
    #[default]
    New,
    Continue,
}

/// Which thread a chat goes to: a mode word (`new`, `continue`: the thread the latest run
/// used, sent by the ids the node reported), `{ id: latest }` (the same, with the id read from
/// the thread list), or `{ name: "label" }` (a new thread with that label, as written).
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ThreadSel {
    Mode(ThreadMode),
    ById(ThreadById),
    Label(ThreadLabel),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadLabel {
    pub name: String,
}

impl Default for ThreadSel {
    fn default() -> Self {
        ThreadSel::Mode(ThreadMode::New)
    }
}

/// `{ id: latest }` reads the id from the thread list; `{ id: "{{var}}", space: "{{var}}" }`
/// writes into a thread the scenario remembered (one vamd opened, such as a request thread).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadById {
    pub id: ThreadIdSel,
    /// With an `id` that is not `latest`: the Space id, usually a remembered `{{var}}`.
    pub space: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ThreadIdSel {
    Latest(Latest),
    Remembered(String),
}

/// A chat message: a bare string, or the full form.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Chat {
    Text(String),
    Full(Box<ChatFull>),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatFull {
    pub text: String,
    /// Alias of the agent piece to talk to; the only agent when omitted.
    pub agent: Option<String>,
    #[serde(default)]
    pub thread: ThreadSel,
    pub budget: Option<String>,
    /// `false` returns once the run is created, without waiting for it to end or park.
    #[serde(default = "yes")]
    pub wait: bool,
    /// `true`: run the owner's draft of the agent (`agentRef.version` prerelease `draft`).
    /// `false`: pin the release the world piece made (1.0.0), so a draft the owner has since
    /// saved is not followed. Omitted: no version, which follows the owner's draft once one
    /// exists and the latest release before.
    pub draft: Option<bool>,
    /// Alias of the `org` piece whose identity runs it; the bootstrap key when omitted.
    #[serde(rename = "as")]
    pub as_: Option<String>,
    /// Harness switches for this run, sent as the run's `inputs.harness`; none when omitted.
    pub harness: Option<serde_yaml::Value>,
    /// The `inputs.model` this run names. Omitted: the runner's model. `none`: no model at all,
    /// so the node picks one.
    pub model: Option<String>,
    /// `true`: a 4xx answer to the start is the expected outcome (`expect: { refused: true }`
    /// then checks it) instead of a failed step.
    #[serde(default)]
    pub refused: bool,
    /// Alias of an `agent` piece sent as the run's `inlineAgent` (its `spec`, no `agentRef`).
    /// vamd accepts no inline agent, so `check` needs `refused: true` with it.
    pub inline: Option<String>,
    /// Alias of a `playbook` piece sent as the run's `inlinePlaybook`, with `agent:` or
    /// `inline:`. Needs `refused: true` as well.
    #[serde(rename = "inlinePlaybook")]
    pub inline_playbook: Option<String>,
    /// Extra run `inputs`: what an inline playbook's schema requires, an App run's `surface`, or
    /// a host-written key a caller tries to set.
    #[serde(default)]
    pub inputs: BTreeMap<String, serde_yaml::Value>,
    /// Alias of an `app` piece: the run starts with that App's key, in the Space named by
    /// `space`, and names no agent (the App's pin decides).
    pub app: Option<String>,
    /// With `app`: the Space id, usually a remembered `{{var}}`.
    pub space: Option<String>,
    /// People tagged in this message: `{<alias>.userId}` placeholders or literal user ids,
    /// sent as `mentions: [{userId}]` on `POST /v1/runs`.
    #[serde(default)]
    pub mentions: Vec<String>,
}

fn yes() -> bool {
    true
}

impl Chat {
    pub fn text(&self) -> &str {
        match self {
            Chat::Text(t) => t,
            Chat::Full(f) => &f.text,
        }
    }
    pub fn agent(&self) -> Option<&str> {
        match self {
            Chat::Text(_) => None,
            Chat::Full(f) => f.agent.as_deref(),
        }
    }
    pub fn thread_sel(&self) -> Option<&ThreadSel> {
        match self {
            Chat::Text(_) => None,
            Chat::Full(f) => Some(&f.thread),
        }
    }
    pub fn mentions(&self) -> &[String] {
        match self {
            Chat::Text(_) => &[],
            Chat::Full(f) => &f.mentions,
        }
    }
    /// Whether the step waits for the run to end or park (`wait: false` does not).
    pub fn wait(&self) -> bool {
        match self {
            Chat::Text(_) => true,
            Chat::Full(f) => f.wait,
        }
    }
    pub fn draft(&self) -> Option<bool> {
        match self {
            Chat::Text(_) => None,
            Chat::Full(f) => f.draft,
        }
    }
    pub fn identity(&self) -> Option<&str> {
        match self {
            Chat::Text(_) => None,
            Chat::Full(f) => f.as_.as_deref(),
        }
    }
    /// The `app` piece whose key starts the run, when set.
    pub fn app(&self) -> Option<&str> {
        match self {
            Chat::Text(_) => None,
            Chat::Full(f) => f.app.as_deref(),
        }
    }
    /// The Space an `app` run starts in.
    pub fn space(&self) -> Option<&str> {
        match self {
            Chat::Text(_) => None,
            Chat::Full(f) => f.space.as_deref(),
        }
    }
    pub fn harness(&self) -> Option<&serde_yaml::Value> {
        match self {
            Chat::Text(_) => None,
            Chat::Full(f) => f.harness.as_ref(),
        }
    }
    pub fn model(&self) -> Option<&str> {
        match self {
            Chat::Text(_) => None,
            Chat::Full(f) => f.model.as_deref(),
        }
    }
    /// Whether a 4xx answer to the start is expected (checked by `expect: { refused }`).
    pub fn refused(&self) -> bool {
        matches!(self, Chat::Full(f) if f.refused)
    }
    /// The `agent` piece sent inline, when set.
    pub fn inline(&self) -> Option<&str> {
        match self {
            Chat::Text(_) => None,
            Chat::Full(f) => f.inline.as_deref(),
        }
    }
    /// The `playbook` piece sent inline, when set.
    pub fn inline_playbook(&self) -> Option<&str> {
        match self {
            Chat::Text(_) => None,
            Chat::Full(f) => f.inline_playbook.as_deref(),
        }
    }
    /// Extra run inputs sent with an inline playbook.
    pub fn inputs(&self) -> Option<&BTreeMap<String, serde_yaml::Value>> {
        match self {
            Chat::Text(_) => None,
            Chat::Full(f) => Some(&f.inputs),
        }
    }
    /// The `e2e-step:<label>` label the message carries.
    pub fn label(&self) -> Option<String> {
        label_of(self.text())
    }
}

/// The label of the last `e2e-step:<label>` in `text` (the mock reads the same one).
pub fn label_of(text: &str) -> Option<String> {
    let marker = vam_inference::mock_script::STEP_MARKER;
    let rest = &text[text.rfind(marker)? + marker.len()..];
    let label: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
    (!label.is_empty()).then_some(label)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecideGate {
    pub option: String,
    pub gate: Option<String>,
    /// The step passes only when vamd answers 4xx and the gate stays pending.
    #[serde(default)]
    pub refused: bool,
    /// Alias of the `org` piece whose identity decides; the run's identity when omitted.
    #[serde(rename = "as")]
    pub as_: Option<String>,
    /// As for `approve`: `cli` or `app`.
    pub via: Option<crate::engine::notifications::Via>,
}

/// `submit`: decides a gate SUBMITTED with `response`, picked by its step id across the
/// scenario's runs like `approve: { gate }`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submit {
    /// Step id of the gate (`background_review`).
    pub gate: String,
    /// The decision's `response` object.
    pub response: BTreeMap<String, serde_yaml::Value>,
    /// The step passes only when vamd answers 4xx and the gate stays pending.
    #[serde(default)]
    pub refused: bool,
    /// Alias of the `org` piece whose identity decides; the run's identity when omitted.
    #[serde(rename = "as")]
    pub as_: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartPlaybook {
    /// Alias of the playbook piece.
    pub playbook: String,
    /// Alias of the agent piece; the only agent when omitted.
    pub agent: Option<String>,
    /// The `e2e-step` label the run's first message carries (the engine writes the marker).
    pub label: Option<String>,
    #[serde(default)]
    pub inputs: BTreeMap<String, serde_yaml::Value>,
    /// As for `chat`: `true` runs the owner's draft, `false` pins the release.
    pub draft: Option<bool>,
    /// Alias of the `org` piece whose identity runs it; the bootstrap key when omitted.
    #[serde(rename = "as")]
    pub as_: Option<String>,
    /// As for `chat`: harness switches sent as the run's `inputs.harness`.
    pub harness: Option<serde_yaml::Value>,
}

/// An assertion. Exactly one family: `run`, `event`, `approval`, `gate`, `step`, `file`,
/// `thread` or `refused`. `step` is a family of its own (with `state`) unless `gate` is set,
/// where it picks the gate's step.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    /// Reads the run at this index (from 0, in the order the scenario saw its runs) instead of
    /// the latest one. Applies to `run`, `event`, `approval`, `gate`, `step`, `file`, `thread`,
    /// `thread-records`, `thread-info` and `receipt`.
    pub of: Option<usize>,
    pub run: Option<String>,
    pub event: Option<String>,
    /// With `event`: no matching event may appear. Holds once the run has ended or parked and
    /// settled; fails as soon as one appears.
    pub absent: Option<bool>,
    pub tool: Option<String>,
    pub fields: Option<BTreeMap<String, serde_yaml::Value>>,
    pub approval: Option<String>,
    /// `pending`: a gate of the run waits for a decision (`step` picks it, `fields` match its
    /// claims).
    pub gate: Option<String>,
    /// A playbook step id; pairs with `state` (or with `gate`).
    pub step: Option<String>,
    pub state: Option<String>,
    pub file: Option<FileExpect>,
    pub refused: Option<bool>,
    /// With `refused`: the refusal's answer body contains this text.
    pub contains: Option<String>,
    /// With `refused`: the refusal's exact HTTP status.
    pub status: Option<u16>,
    /// `node: { fields }`: `GET /v1/node` fields (dotted paths from the response body).
    pub node: Option<NodeExpect>,
    /// `plain-http: refused`: a plain-HTTP request to vamd's address gets no API answer.
    #[serde(rename = "plain-http")]
    pub plain_http: Option<String>,
    /// `vmm: jailed` (or `{ jailed: true, under: <dir> }`): the Firecracker process on the host.
    pub vmm: Option<VmmExpect>,
    pub thread: Option<ThreadExpect>,
    /// `thread-records: { kind, role, view, min, fields }`: every record of `kind` (and of
    /// `message.role` when given) in the latest run's thread matches `fields`.
    #[serde(rename = "thread-records")]
    pub thread_records: Option<ThreadRecordsExpect>,
    /// `thread-info: { fields }`: `GET /v1/workspaces/{ws}/threads/{thread}` of the latest run.
    #[serde(rename = "thread-info")]
    pub thread_info: Option<ThreadInfoExpect>,
    /// `receipt: { fields }`: the latest run's `GET /v1/runs/{id}/receipt` body.
    pub receipt: Option<ReceiptExpect>,
    /// `secret-absent: { secret }`: no form of the named `secret` piece's value is in anything
    /// the latest run left behind.
    #[serde(rename = "secret-absent")]
    pub secret_absent: Option<SecretAbsent>,
    /// `flood: { rateLimited, retryAfter, recovers }`: what the latest `flood` step saw.
    pub flood: Option<FloodExpect>,
    /// `grant: { tool, fields, count, absent }`: the user's grants (`GET /v1/keys?holder=broker`).
    pub grant: Option<Box<crate::engine::triggers::GrantExpect>>,
    /// `fire: { outcomes, reason, sameRun }`: what the latest `fire-trigger` step saw.
    pub fire: Option<Box<crate::engine::triggers::FireExpect>>,
    /// `spaces: { workspace, fields }`: the Space `GET /v1/spaces` lists for a workspace.
    pub spaces: Option<Box<crate::engine::triggers::SpacesExpect>>,
    /// `threads: { workspace, fields }`: the workspace's thread list entry for a thread.
    pub threads: Option<Box<crate::engine::triggers::ThreadsExpect>>,
    /// `runs: { count }`: how many runs the node lists for the scenario's agent.
    pub runs: Option<Box<crate::engine::triggers::RunsExpect>>,
    /// `ledger: { piece, tool, title?, count }`: lines in the effects test broker's own ledger.
    pub ledger: Option<Box<crate::engine::effects::LedgerExpect>>,
    /// `scheduled-runs: { count, within }`: runs the schedule broker started in this scenario.
    #[serde(rename = "scheduled-runs")]
    pub scheduled_runs: Option<Box<crate::engine::schedule::ScheduledRunsExpect>>,
    /// `notifications: { kind, count, run, unread, state, fields, absent, as, within }`: the user's list.
    pub notifications: Option<Box<crate::engine::notifications::NotificationsExpect>>,
    /// `notification-summary: { action, warn, unread, as, within }`: the badge counts.
    #[serde(rename = "notification-summary")]
    pub notification_summary: Option<Box<crate::engine::notifications::SummaryExpect>>,
    /// `channel-messages: { to, kind, count, buttons, openInVam, inputs, updated, mentions, absent, within }`.
    #[serde(rename = "channel-messages")]
    pub channel_messages: Option<Box<crate::engine::channels::ChannelMessagesExpect>>,
    /// `broker-state: { piece, lacks }`: the notification broker keeps no credential.
    #[serde(rename = "broker-state")]
    pub broker_state: Option<Box<crate::engine::channels::BrokerStateExpect>>,
    /// `connectors: { id, as, fields, absent }`: one connector in `GET /v1/connectors`.
    pub connectors: Option<Box<crate::engine::connectors::ConnectorsExpect>>,
    /// `copies: { key, app, has, lacks, ... }`: what lies on the pretend storage.
    pub copies: Option<Box<crate::engine::copies::CopiesExpect>>,
    /// `same-data: [ page ids ]`: both machines have the same histories, version by version.
    #[serde(rename = "same-data")]
    pub same_data: Option<Vec<String>>,
    /// `mock-requests: { piece, path, has, lacks, count }`: what a mock provider saw.
    #[serde(rename = "mock-requests")]
    pub mock_requests: Option<Box<crate::engine::connectors::MockRequestsExpect>>,
    /// `agent-stats: { piece, version, k, fields }`: `GET /v1/agents/{urn}/outcomes`.
    #[serde(rename = "agent-stats")]
    pub agent_stats: Option<Box<crate::engine::outcomes::AgentStatsExpect>>,
    /// `release-diff: { piece, version, k, fields }`: `GET /v1/agents/{urn}/outcomes/diff`.
    #[serde(rename = "release-diff")]
    pub release_diff: Option<Box<crate::engine::outcomes::ReleaseDiffExpect>>,
    /// `marketplaces: { marketplace, as, fields, absent }`: one entry of `GET /v1/marketplaces`.
    pub marketplaces: Option<Box<crate::engine::marketplace::MarketplacesExpect>>,
    /// `listings: { marketplace, listing, as, fields, absent }`: one marketplace listing.
    pub listings: Option<Box<crate::engine::marketplace::ListingsExpect>>,
    /// `catalog: { kind, urnPrefix, as, count, fields }`: catalog rows under a URN prefix.
    pub catalog: Option<Box<crate::engine::marketplace::CatalogExpect>>,
}

impl Expect {
    /// How many families are set (`tool` belongs to `event`/`approval`, `fields` to `event`/`approval`/`gate`).
    pub fn families(&self) -> usize {
        [
            self.run.is_some(),
            self.event.is_some(),
            self.approval.is_some(),
            self.gate.is_some(),
            self.step.is_some() && self.gate.is_none(),
            self.file.is_some(),
            self.refused.is_some(),
            self.node.is_some(),
            self.plain_http.is_some(),
            self.vmm.is_some(),
            self.thread.is_some(),
            self.thread_records.is_some(),
            self.thread_info.is_some(),
            self.receipt.is_some(),
            self.secret_absent.is_some(),
            self.flood.is_some(),
            self.grant.is_some(),
            self.fire.is_some(),
            self.spaces.is_some(),
            self.threads.is_some(),
            self.runs.is_some(),
            self.scheduled_runs.is_some(),
            self.ledger.is_some(),
            self.notifications.is_some(),
            self.notification_summary.is_some(),
            self.channel_messages.is_some(),
            self.broker_state.is_some(),
            self.connectors.is_some(),
            self.copies.is_some(),
            self.same_data.is_some(),
            self.mock_requests.is_some(),
            self.agent_stats.is_some(),
            self.release_diff.is_some(),
            self.marketplaces.is_some(),
            self.listings.is_some(),
            self.catalog.is_some(),
        ]
        .iter()
        .filter(|b| **b)
        .count()
    }
}

/// A message of the latest run's thread, as the thread API lists it: some
/// message of `role` whose text contains `contains`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadExpect {
    pub role: String,
    pub contains: String,
    /// The matched message's text is at most this many bytes.
    #[serde(rename = "maxBytes")]
    pub max_bytes: Option<usize>,
    /// `true`: no message of `role` contains the text (read once the run has ended).
    pub absent: Option<bool>,
}

/// Records of the latest run's thread, as the messages API lists them (`view` defaults to `all`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadRecordsExpect {
    /// Record kind (`message`, `task_start`, ...).
    pub kind: String,
    /// Only records whose `message.role` is this.
    pub role: Option<String>,
    /// `all` (default) or `context`.
    pub view: Option<String>,
    /// Only message records whose text (parts, tool calls and results) contains this.
    pub contains: Option<String>,
    /// With `contains`: the same record's text must also hold this.
    pub and: Option<String>,
    /// At most this many records may be selected (to say "exactly one" with `min`).
    pub max: Option<usize>,
    /// At least this many records must be selected (default 1).
    pub min: Option<usize>,
    /// `true`: `fields` select records (the ones that match are counted against `min`/`max`)
    /// instead of every selected record having to match them.
    pub any: Option<bool>,
    /// `true`: no record matches (`kind`, `role`, `contains` and `fields` all select), read once
    /// the run has ended. Takes no `min` or `max`.
    pub absent: Option<bool>,
    /// Dotted paths into each record; exact, `contains`, `matches`, `present`, `absent`.
    #[serde(default)]
    pub fields: std::collections::BTreeMap<String, serde_yaml::Value>,
}

/// The thread read of the latest run's thread.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadInfoExpect {
    /// Dotted paths into the thread body, same matchers.
    pub fields: std::collections::BTreeMap<String, serde_yaml::Value>,
}

/// Dotted camelCase paths over `{receipt, modelAppendix, signature}`; a value is exact,
/// `{ contains: text }`, `{ present: true }` or `{ absent: true }`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptExpect {
    #[serde(default)]
    pub fields: BTreeMap<String, serde_yaml::Value>,
    /// Test-only: a text the whole answer (the receipt, the model appendix and the signature,
    /// as JSON text) must not contain, for a marker that must reach no part of the receipt.
    pub lacks: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeExpect {
    pub fields: BTreeMap<String, serde_yaml::Value>,
    /// Ask again until the fields hold, for at most this long (`90s`): the node reports
    /// background work (an image's golden snapshot) after it is ready.
    pub within: Option<String>,
}

/// `vmm: jailed`, or the map form with the jail's base directory.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum VmmExpect {
    Word(String),
    Opts(VmmOpts),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VmmOpts {
    pub jailed: bool,
    pub under: Option<String>,
    /// `filter`: the process also runs under a seccomp filter (`Seccomp: 2` in its status).
    pub seccomp: Option<String>,
}

impl VmmExpect {
    /// The jail base directory the process root must sit under.
    pub fn under(&self) -> String {
        match self {
            VmmExpect::Opts(VmmOpts { under: Some(u), .. }) => u.clone(),
            _ => "/srv/jailer".to_string(),
        }
    }
    /// Whether the process must also run under a seccomp filter.
    pub fn wants_seccomp(&self) -> bool {
        matches!(self, VmmExpect::Opts(VmmOpts { seccomp: Some(s), .. }) if s == "filter")
    }
    pub fn is_jailed(&self) -> bool {
        match self {
            VmmExpect::Word(w) => w == "jailed",
            VmmExpect::Opts(o) => o.jailed,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileExpect {
    pub agent: Option<String>,
    pub path: String,
    pub present: Option<bool>,
    pub absent: Option<bool>,
    pub equals: Option<String>,
    /// The file's text holds this (for wording a real model chooses).
    pub contains: Option<String>,
}

impl Scenario {
    /// All steps in order, `when` then `then`, with their `when.N` / `then.N` position.
    pub fn steps(&self) -> impl Iterator<Item = (String, &Step)> {
        let w = self
            .when
            .iter()
            .enumerate()
            .map(|(i, s)| (format!("when.{i}"), s));
        let t = self
            .then
            .iter()
            .enumerate()
            .map(|(i, s)| (format!("then.{i}"), s));
        w.chain(t)
    }
}

// ---- secret-absent and flood -----------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretAbsent {
    /// Alias of a `secret` piece of `given`, or of a `git-marketplace` piece with `needsKey`.
    pub secret: String,
    /// Search the node itself too: vamd's log and every file of its state folder, the database and
    /// the marketplace cache among them.
    #[serde(default)]
    pub node: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetNode {
    pub allowed_models: Vec<String>,
    pub default_model: Option<String>,
    /// `vercel` or `openrouter`: where a slash model id the catalog does not know goes.
    pub default_gateway: Option<String>,
    /// The node's document reader (`""` clears it; omitted leaves it).
    pub document_reader_model: Option<String>,
}

/// `node-script`: runs `node <script>` from the repo root. The script gets `VAM_URL`, `VAM_APP_KEY`
/// (the App key of the `app` piece `as`), `VAM_APP_ID`, `VAM_OWNER_TOKEN` (the key of the `org`
/// piece `ownerAs`, when named) and `NODE_EXTRA_CA_CERTS`, and nothing else from the host. A
/// script that does not exist yet is `product` (the phase adds it); a missing `node` is `env`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NodeScript {
    /// Path of the script from the repo root, for example `sdk/typescript/e2e/follow.mjs`.
    pub script: String,
    /// Alias of the `app` piece whose key the script holds.
    #[serde(rename = "as")]
    pub as_: String,
    /// Alias of the `org` piece whose key is `VAM_OWNER_TOKEN`.
    pub owner_as: Option<String>,
    /// Arguments after the script path.
    #[serde(default)]
    pub args: Vec<String>,
    /// `ok` or `fail`; the exit the script must have.
    pub exit: Option<CliExit>,
    /// Text the combined output must contain.
    #[serde(default)]
    pub contains: Vec<String>,
    /// Text the combined output must not contain.
    #[serde(default)]
    pub absent: Vec<String>,
    /// The `e2e-step:<label>` labels of the model messages the script sends, so `check` can
    /// match them with the scenario's `mock:` rules.
    #[serde(default)]
    pub sends: Vec<String>,
    /// Seconds before the script is killed (default 60; a hang is `product`).
    pub timeout: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sleep {
    pub secs: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadContext {
    pub fail: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flood {
    /// Alias of the `org` piece whose key sends the requests; the bootstrap key when omitted.
    #[serde(rename = "as")]
    pub as_: Option<String>,
    pub path: String,
    pub count: u32,
    /// HTTP method (`get` by default). A write goes out with a fresh `Idempotency-Key` per request.
    pub method: Option<String>,
    /// JSON body of every request (string values take the usual placeholders).
    pub body: Option<serde_yaml::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FloodExpect {
    /// At least this many requests were answered 429.
    pub rate_limited: Option<AtLeast>,
    /// `present`: the 429 answers carry a `Retry-After` header.
    pub retry_after: Option<String>,
    /// `true`: after sleeping `Retry-After`, one request with the same key is answered 2xx.
    pub recovers: Option<bool>,
    /// Exact counts of answers by status (and `errorCode`, when given): every listed pair must
    /// match its count.
    pub answers: Option<Vec<FloodCount>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FloodCount {
    pub status: u16,
    /// The body's `errorCode` (else `code`); any when omitted.
    pub error_code: Option<String>,
    pub count: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AtLeast {
    pub at_least: u32,
}

#[cfg(test)]
mod harness_tests {
    #[test]
    fn submit_names_a_gate_and_a_response() {
        let s: Step = serde_yaml::from_str(
            "submit: { gate: background_review, response: { choice: changes, message: hi }, as: member }",
        )
        .unwrap();
        assert!(matches!(&s, Step::Submit(x)
            if x.gate == "background_review" && x.response.len() == 2 && x.as_.as_deref() == Some("member")));
        assert!(serde_yaml::from_str::<Step>("submit: { gate: g }").is_err());
    }

    use super::*;

    #[test]
    fn flood_takes_a_method_a_body_and_answer_counts_and_sleep_parses() {
        let Step::Flood(f) = serde_yaml::from_str::<Step>(
            "flood: { path: /v1/pages/x/calls, count: 6, method: post, body: { action: slow } }",
        )
        .unwrap() else {
            panic!("a flood step");
        };
        assert_eq!(f.method.as_deref(), Some("post"));
        assert!(f.body.is_some());
        let x: FloodExpect = serde_yaml::from_str(
            "answers: [{ status: 200, count: 5 }, { status: 429, errorCode: app_busy, count: 1 }]",
        )
        .unwrap();
        let a = x.answers.unwrap();
        assert_eq!(a[1].error_code.as_deref(), Some("app_busy"));
        assert_eq!(a[1].count, 1);
        let Step::Sleep(w) = serde_yaml::from_str::<Step>("sleep: { secs: 12 }").unwrap() else {
            panic!("a sleep step");
        };
        assert_eq!(w.secs, 12);
        assert!(serde_yaml::from_str::<Step>("sleep: { secs: 1, more: 2 }").is_err());
    }

    #[test]
    fn publish_skill_takes_an_identity_and_releases_unless_told_not_to() {
        let publish = |yaml: &str| -> PublishSkill {
            let Step::PublishSkill(p) = serde_yaml::from_str::<Step>(yaml).unwrap() else {
                panic!("a publish-skill step");
            };
            p
        };
        let p = publish("publish-skill: { piece: skill-x }");
        assert_eq!(
            (p.as_.as_deref(), p.release, p.refused),
            (None, true, false)
        );
        let p = publish("publish-skill: { piece: skill-x, as: pub, release: false }");
        assert_eq!((p.as_.as_deref(), p.release), (Some("pub"), false));
        assert!(
            serde_yaml::from_str::<Step>("publish-skill: { piece: s, relase: false }").is_err()
        );
    }

    #[test]
    fn start_playbook_names_a_deferred_agent_and_an_identity() {
        let Step::StartPlaybook(sp) = serde_yaml::from_str::<Step>(
            "start-playbook: { playbook: pb, agent: a, draft: true, as: member, label: mp, inputs: { topic: e2e } }",
        )
        .unwrap() else {
            panic!("a start-playbook step");
        };
        assert_eq!(
            (sp.agent.as_deref(), sp.as_.as_deref(), sp.draft),
            (Some("a"), Some("member"), Some(true))
        );
    }

    #[test]
    fn thread_is_a_mode_word_or_an_id_of_the_latest() {
        let thread = |yaml: &str| -> ThreadSel {
            let Step::Chat(Chat::Full(f)) = serde_yaml::from_str::<Step>(yaml).unwrap() else {
                panic!("a full chat")
            };
            f.thread
        };
        assert!(matches!(
            thread("chat: { text: hi }"),
            ThreadSel::Mode(ThreadMode::New)
        ));
        assert!(matches!(
            thread("chat: { text: hi, thread: continue }"),
            ThreadSel::Mode(ThreadMode::Continue)
        ));
        assert!(matches!(
            thread("chat: { text: hi, thread: { id: latest } }"),
            ThreadSel::ById(_)
        ));
        assert!(matches!(
            thread("chat: { text: hi, thread: { name: \"my notes\" } }"),
            ThreadSel::Label(l) if l.name == "my notes"
        ));
        for bad in ["thread: forever", "thread: { id: [1] }"] {
            assert!(serde_yaml::from_str::<Step>(&format!("chat: {{ text: hi, {bad} }}")).is_err());
        }
    }

    #[test]
    fn thread_by_remembered_id_parses() {
        let Step::Chat(Chat::Full(f)) = serde_yaml::from_str::<Step>(
            "chat: { text: hi, thread: { id: '{{rq_thread}}', space: '{{rq_space}}' } }",
        )
        .unwrap() else {
            panic!("a full chat")
        };
        let ThreadSel::ById(by) = f.thread else {
            panic!("an id")
        };
        assert!(matches!(by.id, ThreadIdSel::Remembered(ref s) if s == "{{rq_thread}}"));
        assert_eq!(by.space.as_deref(), Some("{{rq_space}}"));
        assert!(
            serde_yaml::from_str::<Step>("chat: { text: hi, thread: { id: x, other: 1 } }")
                .is_err()
        );
    }

    #[test]
    fn chat_takes_inline_parts_and_expect_takes_a_status() {
        let Step::Chat(c) = serde_yaml::from_str::<Step>(
            "chat: { text: hi, inline: probe, inlinePlaybook: pb, as: m, refused: true }",
        )
        .unwrap() else {
            panic!("a chat")
        };
        assert_eq!(
            (c.inline(), c.inline_playbook(), c.refused()),
            (Some("probe"), Some("pb"), true)
        );
        let Step::Chat(plain) = serde_yaml::from_str::<Step>("chat: hi").unwrap() else {
            panic!("a chat")
        };
        assert_eq!((plain.inline(), plain.inline_playbook()), (None, None));
        assert!(serde_yaml::from_str::<Step>("chat: { text: hi, inline_playbook: pb }").is_err());
        let Step::Chat(c) =
            serde_yaml::from_str::<Step>("chat: { text: hi, inputs: { topic: x } }").unwrap()
        else {
            panic!("a chat")
        };
        assert_eq!(c.inputs().map(|m| m.len()), Some(1));
        let Step::Expect(e) =
            serde_yaml::from_str::<Step>("expect: { refused: true, status: 400, contains: x }")
                .unwrap()
        else {
            panic!("an expect")
        };
        assert_eq!((e.status, e.families()), (Some(400), 1));
    }

    #[test]
    fn thread_records_and_thread_info_parse() {
        let Step::Expect(e) = serde_yaml::from_str::<Step>(
            "expect: { thread-records: { kind: task_start, role: user, min: 2, fields: { detail.source.kind: person, author: { absent: true } } } }",
        )
        .unwrap() else {
            panic!("an expect")
        };
        let t = e.thread_records.clone().unwrap();
        assert_eq!(
            (t.kind.as_str(), t.min, t.fields.len()),
            ("task_start", Some(2), 2)
        );
        assert_eq!(e.families(), 1);
        let Step::Expect(e) =
            serde_yaml::from_str::<Step>("expect: { thread-info: { fields: { children: [] } } }")
                .unwrap()
        else {
            panic!("an expect")
        };
        assert_eq!((e.thread_info.is_some(), e.families()), (true, 1));
        assert!(
            serde_yaml::from_str::<Step>("expect: { thread-info: { fields: {}, x: 1 } }").is_err()
        );
    }

    #[test]
    fn thread_context_and_absent_records_parse() {
        let Step::ThreadContext(c) =
            serde_yaml::from_str::<Step>("thread-context: { fail: true }").unwrap()
        else {
            panic!("a thread-context step")
        };
        assert!(c.fail);
        assert!(serde_yaml::from_str::<Step>("thread-context: {}").is_err());
        assert!(serde_yaml::from_str::<Step>("thread-context: { fail: true, x: 1 }").is_err());
        let Step::Expect(e) = serde_yaml::from_str::<Step>(
            "expect: { thread-records: { kind: rollback, absent: true } }",
        )
        .unwrap() else {
            panic!("an expect")
        };
        assert_eq!(e.thread_records.and_then(|t| t.absent), Some(true));
    }

    #[test]
    fn harness_parses_on_chat_and_start_playbook() {
        let c: Step =
            serde_yaml::from_str("chat: { text: hi, harness: { loop: { detect: true } } }")
                .unwrap();
        let Step::Chat(c) = c else { panic!("a chat") };
        assert!(c.harness().is_some());
        let p: Step = serde_yaml::from_str(
            "start-playbook: { playbook: p, harness: { context: { reciteTodo: true } } }",
        )
        .unwrap();
        let Step::StartPlaybook(p) = p else {
            panic!("a playbook start")
        };
        assert!(p.harness.is_some());
        let plain: Step = serde_yaml::from_str("chat: hi").unwrap();
        let Step::Chat(plain) = plain else {
            panic!("a chat")
        };
        assert!(plain.harness().is_none());
        assert!(serde_yaml::from_str::<Step>("chat: { text: hi, harnes: {} }").is_err());
    }

    #[test]
    fn model_route_must_be_one_of_the_six() {
        for r in vam_spec::triage::ROUTES {
            let m: ModelBlock =
                serde_yaml::from_str(&format!("{{ task: t, version: 0.6.0, route: {r} }}"))
                    .unwrap();
            assert_eq!(m.route_error(), None, "{r}");
        }
        let bad: ModelBlock =
            serde_yaml::from_str("{ task: t, version: 0.6.0, route: refuse }").unwrap();
        let e = bad.route_error().unwrap();
        assert!(e.contains("refuse") && e.contains("do, make, ask"), "{e}");
        // A block without `route` parses as before and has nothing to refuse.
        let none: ModelBlock = serde_yaml::from_str("{ task: t, version: 0.6.0, k: 3 }").unwrap();
        assert_eq!(
            (none.route.clone(), none.k, none.route_error()),
            (None, 3, None)
        );
    }
}
