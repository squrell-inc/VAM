//! `try_app` (agent-apps UA3): an agent presses the buttons of its app on a throwaway copy, and
//! sees what broke before it publishes (UA-R44 to UA-R55).
//!
//! The tool runs in the agent loop, like `view_page`: it needs the round's remaining time and the
//! run's lease. The steps of a call, in order:
//!
//! 1. the arguments ([`Args::read`]), then `page.json` with the check that publishing uses;
//! 2. the copy ([`copy::AppCopy`]), made while no app's logic runs in this machine
//!    ([`APP_FILES`]), from descriptors that never follow a link;
//! 3. the page, checked and drawn by the limited `vam-doc` child, never in this process;
//! 4. each press, by the code of a real press (`app_handler`) with folder rules that leave only
//!    the copy to write to; the page is drawn again after a press that gave new data.
//!
//! An app made of files (full-apps FA4) takes other steps, in [`small`]: its logic is the SQL that
//! the core runs, under the locks of a real press.
//!
//! Nothing is written to the workspace and vamd is asked for no checkpoint: the copy is deleted
//! when the call ends, however it ends.

mod copy;
mod report;
mod small;
#[cfg(test)]
mod tests;
mod walk;

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use prost_types::Struct;
use serde_json::{Map, Value};
use vam_doc::app_page::{AppPageExport, AppPageRequest};
use vam_doc::DocError;
use vam_spec::app_input::check_input;
use vam_spec::app_manifest::{self, AppManifest};
use vam_spec::app_output::{clip_chars, read_answer, HandlerAnswer, MAX_MESSAGE_CHARS};
use vam_spec::app_press::{handler_stdin, PressedBy};
use vam_spec::v1::{RunAppHandlerRequest, RunAppHandlerResponse};

use crate::app_handler::{run_app_handler_with, AppHandlerError, HandlerSetup};
use copy::{AppCopy, AppFolder, CopyStop};
use report::{Press, Report};

pub const TOOL_NAME: &str = vam_spec::validation::TRY_APP_TOOL;

pub const DESCRIPTION: &str = "Test an app before you publish it: presses its buttons on a \
throwaway copy and says what broke. The app's real data is never touched. Use it after you write \
or change an app, and press every button. `data` is `copy` (a copy of today's data, the default), \
`empty` (no data yet) or `sample` (the rows of sample.sql, for an app with app.blocks). Presses \
run in order, each on the data the last one left. The answer says if the page opens, how each \
press ended, the buttons not pressed and the data at the end. \
It opens every screen that links reach and says how each went.";

pub const INPUT_SCHEMA: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The app's app.blocks, such as apps/todo/app.blocks, or the page.json of an older app"},"data":{"type":"string","enum":["copy","empty","sample"]},"presses":{"type":"array","maxItems":40,"items":{"type":"object","properties":{"button":{"type":"string","description":"A name from actions.sql, or from actions in page.json. Leave it out only with `at`, to open and check that place"},"values":{"type":"object","description":"The values the button sends"},"at":{"type":"object","description":"In an app with screens: the screen to press from. Without it, the first one","properties":{"screen":{"type":"string"},"values":{"type":"object","description":"The values of the screen, such as a record's id or a search's words"}},"required":["screen"]}}}}},"required":["path"]}"#;

/// Most presses in one call (UA-R44).
const MAX_PRESSES: usize = 40;
/// The longest `timeoutSecs` a test accepts; the node's own limit is left to publishing (UA-R48).
const MAX_TIMEOUT_SECS: u64 = 120;
/// Most input of one press, as a real press (AP-R15).
const MAX_INPUT_BYTES: usize = 64 * 1024;
/// A round with less than this left starts no test (UA-R52).
const LEAST_ROUND_TIME: Duration = Duration::from_secs(15);
/// What a test leaves of the round's time, so that it can still answer (UA-R52).
const ROUND_RESERVE: Duration = Duration::from_secs(10);

/// The names a run may use, without `try_app` when a tool it stands on is missing (UA-R41). vamd
/// leaves it out itself; this holds with an older one too.
pub(crate) fn allowed_for(mut names: Vec<String>) -> Vec<String> {
    let offered = |tool: &&str| names.iter().any(|n| n == tool);
    if !vam_spec::validation::TRY_APP_NEEDS.iter().all(offered) {
        names.retain(|n| n != TOOL_NAME);
    }
    names
}

/// How long a test waits for the copies of a crash to be deleted.
const SWEEP_WAIT: Duration = Duration::from_secs(1);

/// The time limits of a call. Tests shorten them.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// The whole call (UA-R52).
    total: Duration,
    /// Waiting for a real press to end (UA-R47).
    busy: Duration,
    /// Making the copy (UA-R47).
    copy: Duration,
    /// One drawing of the page (UA-R51).
    draw: Duration,
    /// Both walks through the screens of an app (full-apps FA-R395).
    walk: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            total: Duration::from_secs(120),
            busy: Duration::from_secs(35),
            copy: Duration::from_secs(2),
            draw: Duration::from_secs(5),
            walk: Duration::from_secs(20),
        }
    }
}

/// Where a test runs and for whom.
struct Setting<'a> {
    workspace: PathBuf,
    /// The folder the copies are made in, outside the workspace.
    scratch: PathBuf,
    /// The `vam-doc` binary; `None` leaves the page unchecked.
    reader: Option<PathBuf>,
    /// The `vam-app` binary, which runs an app made of files; `None` can't test one.
    core: Option<PathBuf>,
    agent_name: &'a str,
    /// The person of the run, for `:person` in an app made of files; empty when not known.
    person: &'a str,
    /// The lease the running press is registered under, so that a stopped run stops the test.
    lease: Option<&'a str>,
    files: &'static AppFiles,
    limits: Limits,
}

/// Runs one call. `remaining` is what is left of the round's time. The error is the text of a tool
/// error: nothing was pressed, or the machine can't run an app's logic.
pub async fn run(
    args: &Struct,
    agent_name: &str,
    person: &str,
    lease: Option<&str>,
    remaining: Duration,
) -> Result<String, String> {
    let setting = Setting {
        workspace: crate::primitives::workspace_root(),
        scratch: PathBuf::from("/tmp"),
        reader: crate::docs::find_vam_doc(),
        core: crate::core_run::find_core(),
        agent_name,
        person,
        lease,
        files: &APP_FILES,
        limits: Limits::default(),
    };
    run_in(args, &setting, remaining).await
}

async fn run_in(
    args: &Struct,
    setting: &Setting<'_>,
    remaining: Duration,
) -> Result<String, String> {
    let args = Args::read(args)?;
    if remaining < LEAST_ROUND_TIME {
        return Err(
            "no_time_left: too little of this step's time is left for a test; call try_app again, on its own"
                .to_string(),
        );
    }
    let limit = setting.limits.total.min(remaining - ROUND_RESERVE);
    let deadline = Instant::now() + limit;
    if !crate::app_handler::network_deny_available() {
        return Err(machine_unavailable(
            "this machine cannot run an app without internet access",
        ));
    }

    if args.small {
        return small::run(&args, setting, deadline).await;
    }

    let folder = AppFolder::open(&setting.workspace, &args.dir)?;
    let manifest = read_manifest(&folder)?;
    let mut report = Report::new(manifest.actions.clone());

    let (lease, hold) = claim(setting, deadline).await?;
    let Some(hold) = hold else {
        report.out_of_time(&args.presses);
        return Ok(report.text());
    };
    let made = {
        let (scratch, manifest) = (setting.scratch.clone(), manifest.clone());
        let (with_data, stop_at) = (
            args.data == Data::Copy,
            deadline.min(Instant::now() + setting.limits.copy),
        );
        tokio::task::spawn_blocking(move || {
            AppCopy::make(&folder, &manifest, with_data, &scratch, stop_at, hold)
        })
        .await
        .map_err(|e| machine_unavailable(&format!("the copy stopped ({e})")))?
    };
    let copy = match made {
        Ok(copy) => copy,
        Err(CopyStop::OutOfTime) if left(deadline).is_zero() => {
            report.out_of_time(&args.presses);
            return Ok(report.text());
        }
        Err(stop) => return Err(stop.text(setting.limits.copy)),
    };
    report.left_out = copy.left_out.clone();

    let mut test = Test {
        setting,
        manifest: &manifest,
        copy: &copy,
        deadline,
        lease: &lease,
    };
    report.state = copy.snapshot.clone();
    let page = test.draw(report.state.clone()).await;
    report.first_page(page);
    for (number, press) in args.presses.iter().enumerate() {
        let (press, state) = test.press(number, press).await?;
        report.push(press);
        if let Some(state) = state {
            report.state = Some(state.clone());
            let page = test.draw(Some(state)).await;
            report.page_after_press(page);
        }
    }
    Ok(report.text())
}

/// What a test takes before it copies: its place under the run's lease, so that from here on a
/// stopped run is seen, also while this waits, and the hold under which no app's logic runs. No
/// hold means that the test's own time ran out.
async fn claim(
    setting: &Setting<'_>,
    deadline: Instant,
) -> Result<(LeaseSlot, Option<Hold>), String> {
    let lease = sweep_slot(setting).await;
    let hold = hold_files(setting, deadline, &lease).await?;
    Ok((lease, hold))
}

/// The first half of [`claim`]: the place under the run's lease, after what a crash left is
/// deleted.
async fn sweep_slot(setting: &Setting<'_>) -> LeaseSlot {
    let lease = LeaseSlot::take(setting.lease);
    // What a crash left. No press waits for it, and a large one does not take the test's time:
    // it is deleted on its own thread, whether or not this waits for the end.
    let scratch = setting.scratch.clone();
    let swept = tokio::task::spawn_blocking(move || copy::sweep(&scratch));
    let _ = tokio::time::timeout(SWEEP_WAIT, swept).await;
    lease
}

/// The second half of [`claim`]: the hold under which no app's logic runs.
async fn hold_files(
    setting: &Setting<'_>,
    deadline: Instant,
    lease: &LeaseSlot,
) -> Result<Option<Hold>, String> {
    // The hold is given back as soon as the copy is made.
    let wait = setting.limits.busy.min(left(deadline));
    let hold = tokio::select! {
        hold = setting.files.copying(wait) => hold,
        () = lease.until_cancelled() => return Err("the run was stopped".to_string()),
    };
    if hold.is_none() && !left(deadline).is_zero() {
        return Err(format!(
            "app_busy: a button of an app was still working after {} seconds; try again later",
            setting.limits.busy.as_secs()
        ));
    }
    Ok(hold)
}

fn left(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now())
}

fn machine_unavailable(why: &str) -> String {
    format!("{}: {why}", crate::app_handler::MACHINE_UNAVAILABLE)
}

// ---- the arguments ----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct WantedPress {
    /// Empty only with `at`: the entry opens that place and presses nothing.
    button: String,
    values: Map<String, Value>,
    /// The place as the agent gave it, checked against `page.json` later (full-apps FA-R394).
    at: Option<Value>,
}

/// What data a test starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Data {
    Copy,
    Empty,
    /// The rows of `sample.sql`, for an app made of files only.
    Sample,
}

#[derive(Debug, Clone, PartialEq)]
struct Args {
    /// The app folder's names, from the workspace down.
    dir: Vec<String>,
    /// Whether the path names an app made of files.
    small: bool,
    data: Data,
    presses: Vec<WantedPress>,
}

impl Args {
    fn read(args: &Struct) -> Result<Self, String> {
        let args = vam_spec::harness::struct_to_json(args);
        // `path`, else `filepath`, as the other file tools and the node read them (BA-R100).
        let key = match (&args["path"], &args["filepath"]) {
            (Value::String(_), _) => "path",
            (_, Value::String(_)) => "filepath",
            _ => "path",
        };
        let path = match &args[key] {
            Value::String(path) if !path.is_empty() => path,
            Value::Null | Value::String(_) => return Err("try_app: path is required".to_string()),
            _ => return Err("try_app: path must be a string".to_string()),
        };
        let data = match &args["data"] {
            Value::Null => Data::Copy,
            Value::String(data) if data == "copy" => Data::Copy,
            Value::String(data) if data == "empty" => Data::Empty,
            Value::String(data) if data == "sample" => Data::Sample,
            _ => return Err("try_app: data must be `copy`, `empty` or `sample`".to_string()),
        };
        let presses = match &args["presses"] {
            Value::Null => &Vec::new(),
            Value::Array(list) => list,
            _ => return Err("try_app: presses must be a list".to_string()),
        };
        if presses.len() > MAX_PRESSES {
            return Err(format!("try_app: presses takes at most {MAX_PRESSES}"));
        }
        let (dir, small) = app_dir(path)?;
        if data == Data::Sample && !small {
            return Err("sample needs an app with app.blocks".to_string());
        }
        Ok(Self {
            dir,
            small,
            data,
            presses: presses
                .iter()
                .enumerate()
                .map(|(i, press)| WantedPress::read(i, press))
                .collect::<Result<_, _>>()?,
        })
    }
}

impl WantedPress {
    fn read(i: usize, press: &Value) -> Result<Self, String> {
        let at = Some(press["at"].clone()).filter(|at| !at.is_null());
        let button = match &press["button"] {
            Value::String(button) if !button.is_empty() => button.clone(),
            Value::Null if at.is_some() => String::new(),
            _ => return Err(format!("try_app: presses[{i}].button must name a button")),
        };
        let values = match &press["values"] {
            Value::Null => Map::new(),
            Value::Object(values) => values.clone(),
            _ => return Err(format!("try_app: presses[{i}].values must be a map")),
        };
        Ok(Self { button, values, at })
    }
}

/// The app folder a `path` names, and whether it is an app made of files. The permission check
/// reads the text with the same reader ([`vam_spec::small_app::tested_app`], FA-R125).
fn app_dir(path: &str) -> Result<(Vec<String>, bool), String> {
    vam_spec::small_app::tested_app(path).ok_or_else(|| {
        format!(
            "try_app: path must name app.blocks or page.json inside the app folder, such as apps/todo/app.blocks or apps/todo/page.json, not `{}`",
            clip_chars(path, MAX_MESSAGE_CHARS)
        )
    })
}

// ---- the app's own files ----------------------------------------------------------------------

/// `page.json`, checked as publishing checks it but for the node's own time limit (UA-R48).
fn read_manifest(folder: &AppFolder) -> Result<AppManifest, String> {
    let invalid = |why: String| {
        app_manifest::ManifestError::Invalid {
            pointer: String::new(),
            message: why,
        }
        .text()
    };
    let bytes = folder
        .read(
            app_manifest::MANIFEST_FILE,
            app_manifest::MAX_MANIFEST_BYTES,
        )
        .map_err(|e| invalid(format!("page.json: {e}")))?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|e| invalid(format!("page.json is not valid JSON ({e})")))?;
    app_manifest::validate(&value, MAX_TIMEOUT_SECS).map_err(|e| e.text())
}

// ---- the page ---------------------------------------------------------------------------------

/// One look at the page.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PageCheck {
    Opens,
    /// It opens, with a warning.
    Warned(String),
    Fault(String),
    NotChecked,
}

/// Has the limited `vam-doc` child check and draw the page of `request`. With it come the names
/// that the drawn screen of an app made of files can send; `None` when they are not known.
async fn draw_page(
    setting: &Setting<'_>,
    deadline: Instant,
    lease: &LeaseSlot,
    request: AppPageRequest,
) -> (PageCheck, Option<Shown>) {
    let Some(reader) = setting.reader.clone() else {
        return (PageCheck::NotChecked, None);
    };
    let time_left = left(deadline);
    if time_left.is_zero() || lease.cancelled() {
        return (PageCheck::NotChecked, None);
    }
    let wall = setting.limits.draw.min(time_left);
    let drawn = tokio::task::spawn_blocking(move || {
        let input = serde_json::to_vec(&request).unwrap_or_default();
        crate::docs::run_child(&reader, &["app-page"], &input, wall).0
    })
    .await;
    let mut found = None;
    let check = match drawn {
        Ok(Ok(out)) => match serde_json::from_slice::<AppPageExport>(&out) {
            Ok(AppPageExport::Ok) => PageCheck::Opens,
            Ok(AppPageExport::Shown {
                actions,
                moves,
                links,
                warning,
            }) => {
                found = Some(Shown {
                    actions,
                    moves,
                    links,
                });
                warning.map_or(PageCheck::Opens, PageCheck::Warned)
            }
            Ok(AppPageExport::Fault(text)) => PageCheck::Fault(text),
            Err(_) => PageCheck::Fault("the page check gave no answer".to_string()),
        },
        Ok(Err(DocError::ParseTimeout)) if wall < setting.limits.draw => PageCheck::NotChecked,
        Ok(Err(DocError::ParseTimeout)) => PageCheck::Fault(format!(
            "drawing the page took longer than {} seconds",
            setting.limits.draw.as_secs()
        )),
        Ok(Err(e)) => PageCheck::Fault(format!("the page could not be drawn ({e})")),
        Err(e) => PageCheck::Fault(format!("the page could not be drawn ({e})")),
    };
    (check, found)
}

/// What a drawn screen of an app made of files told.
struct Shown {
    actions: Vec<String>,
    moves: Vec<vam_doc::app_page::Move>,
    links: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
}

// ---- the test ---------------------------------------------------------------------------------

struct Test<'a> {
    setting: &'a Setting<'a>,
    manifest: &'a AppManifest,
    copy: &'a AppCopy,
    deadline: Instant,
    lease: &'a LeaseSlot,
}

impl Test<'_> {
    /// Checks and draws the page with `data`, with the code that opens an app (UA-R51).
    async fn draw(&mut self, data: Option<Value>) -> PageCheck {
        if self.setting.reader.is_none() {
            return PageCheck::NotChecked;
        }
        let program = match &self.copy.program {
            Ok(program) => program.clone(),
            Err(fault) => return PageCheck::Fault(fault.clone()),
        };
        let request = AppPageRequest {
            app: None,
            dir: self.copy.app.to_string_lossy().into_owned(),
            files: self.copy.pinned.clone(),
            program,
            manifest: self.manifest.value.clone(),
            data,
        };
        draw_page(self.setting, self.deadline, self.lease, request)
            .await
            .0
    }

    /// One press: its line in the answer, and the data it left when it worked and gave any. The
    /// error ends the whole test.
    async fn press(
        &mut self,
        number: usize,
        wanted: &WantedPress,
    ) -> Result<(Press, Option<Value>), String> {
        let press = Press::new(&wanted.button);
        let manifest = self.manifest;
        if wanted.at.is_some() {
            let press = press.result("value_refused").field("at");
            return Ok((press.message("this app has no screens"), None));
        }
        if left(self.deadline).is_zero() || self.lease.cancelled() {
            return Ok((press.result("not_run"), None));
        }
        if manifest.effects.contains(&wanted.button) {
            let why = "it calls a connected tool, which a test does not do";
            return Ok((press.result("connected_tool").message(why), None));
        }
        if !manifest.actions.contains(&wanted.button) {
            let names = manifest.actions.iter().chain(&manifest.effects);
            let names = names.map(String::as_str).collect::<Vec<_>>().join(", ");
            let why = format!("the app has: {names}");
            return Ok((press.result("no_such_button").long_message(&why), None));
        }
        if Value::Object(wanted.values.clone()).to_string().len() > MAX_INPUT_BYTES {
            let why = format!("the input is over {} KiB", MAX_INPUT_BYTES / 1024);
            return Ok((press.failed("input_too_large", &why), None));
        }
        let fields = manifest.value["actions"][&wanted.button].get("input");
        let input = match check_input(fields, &wanted.values) {
            Ok(input) => input,
            Err(e) => {
                let press = press.result("value_refused").field(&e.field);
                return Ok((press.message(&e.message), None));
            }
        };
        let app_limit = Duration::from_secs(manifest.timeout_secs);
        let time_left = left(self.deadline);
        let ran = self
            .run_logic(number, &wanted.button, &input, app_limit.min(time_left))
            .await;
        let response = match ran {
            Ok(response) => response,
            Err(e @ AppHandlerError::MachineUnavailable(_)) => return Err(e.to_string()),
            Err(e) => return Ok((press.failed("handler_not_started", &e.to_string()), None)),
        };
        let press = press.ran();
        Ok(match read_answer(&response) {
            HandlerAnswer::Worked { result, state } => {
                let message = result["message"].as_str().unwrap_or_default();
                (press.result("worked").message(message), state)
            }
            HandlerAnswer::Refused { code, message } => {
                let press = press.result("app_refused").error(&code);
                (press.message(&message), None)
            }
            HandlerAnswer::TimedOut => {
                let why = if time_left < app_limit {
                    "the test's own time ran out".to_string()
                } else {
                    HandlerAnswer::TimedOut
                        .error_text(manifest.timeout_secs)
                        .unwrap_or_default()
                };
                let press = press.result("timed_out").message(&why);
                (press.error_output(&response.stderr_tail), None)
            }
            broken => {
                let why = broken.error_text(manifest.timeout_secs).unwrap_or_default();
                let press = press.failed(broken.error_code().unwrap_or_default(), &why);
                (press.error_output(&response.stderr_tail), None)
            }
        })
    }

    /// Starts the app's logic as a real press does, with the copy as its only place to write
    /// (UA-R50).
    async fn run_logic(
        &self,
        number: usize,
        button: &str,
        input: &Map<String, Value>,
        wall: Duration,
    ) -> Result<RunAppHandlerResponse, AppHandlerError> {
        let request = RunAppHandlerRequest {
            argv: self.manifest.command.clone(),
            cwd: self.copy.app.to_string_lossy().into_owned(),
            stdin: self.stdin(number, button, input),
            timeout: prost_types::Duration::try_from(wall).ok(),
            max_output_bytes: 0,
            snapshot_path: self.manifest.snapshot.clone().unwrap_or_default(),
            only_look: false,
            has_data: false,
        };
        let started = |group: u32| self.lease.running(group);
        let setup = HandlerSetup {
            policy: Some(crate::landlock::LandlockPolicy::for_app_test(&[
                &self.copy.app,
                &self.copy.tmp,
            ])),
            tmpdir: &self.copy.tmp,
            read_only: Some(&self.setting.workspace),
            started: &started,
        };
        let answer = run_app_handler_with(&request, &self.copy.root, setup).await;
        self.lease.running(0);
        answer
    }

    fn stdin(&self, number: usize, button: &str, input: &Map<String, Value>) -> Vec<u8> {
        let call_id = format!("try_{}_{}", self.copy.id, number + 1);
        let by = PressedBy::Agent {
            name: self.setting.agent_name.to_string(),
        };
        handler_stdin(&call_id, button, input, &by, &now_rfc3339())
    }
}

/// Now as `2026-01-01T00:00:00Z`.
fn now_rfc3339() -> String {
    // SAFETY: `time` takes a null pointer, `tm` is plain data, and `gmtime_r` writes only to it.
    let tm = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::gmtime_r(&now, &mut tm);
        tm
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// The run's lease while a test runs: a cancel finds it registered, kills the press that is
/// running, and the test stops there (UA-R55).
struct LeaseSlot(Option<String>);

impl LeaseSlot {
    fn take(lease: Option<&str>) -> Self {
        let lease = lease.filter(|l| !l.is_empty()).map(str::to_string);
        if let Some(lease) = &lease {
            crate::exec::register_active_lease(lease.clone(), 0);
        }
        Self(lease)
    }

    /// Notes the process group of the running press, 0 for none. `false` when the run was stopped.
    fn running(&self, group: u32) -> bool {
        self.0
            .as_deref()
            .is_none_or(|lease| crate::exec::swap_active_lease(lease, group))
    }

    fn cancelled(&self) -> bool {
        !self.running(0)
    }

    async fn until_cancelled(&self) {
        while !self.cancelled() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

impl Drop for LeaseSlot {
    fn drop(&mut self) {
        if let Some(lease) = &self.0 {
            crate::exec::unregister_active_lease(lease);
        }
    }
}

// ---- one user of the app files at a time --------------------------------------------------------

/// Keeps a copy from being made while an app's logic writes (UA-R47). A press waits only while a
/// copy is being made, never for a test that waits its own turn.
pub(crate) struct AppFiles {
    state: Mutex<InUse>,
    changed: tokio::sync::Notify,
}

#[derive(Debug, Default)]
struct InUse {
    presses: usize,
    copying: bool,
}

/// The one of this machine.
pub(crate) static APP_FILES: AppFiles = AppFiles::new();

/// A press, or a copy being made, until it is dropped.
pub(crate) struct Hold {
    files: &'static AppFiles,
    copying: bool,
}

impl AppFiles {
    pub(crate) const fn new() -> Self {
        Self {
            state: Mutex::new(InUse {
                presses: 0,
                copying: false,
            }),
            changed: tokio::sync::Notify::const_new(),
        }
    }

    fn try_hold(&'static self, copying: bool) -> Option<Hold> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.copying || (copying && state.presses > 0) {
            return None;
        }
        if copying {
            state.copying = true;
        } else {
            state.presses += 1;
        }
        Some(Hold {
            files: self,
            copying,
        })
    }

    async fn hold(&'static self, copying: bool) -> Hold {
        loop {
            // Asked for before the look, so that a change in between still wakes this.
            let mut changed = std::pin::pin!(self.changed.notified());
            changed.as_mut().enable();
            if let Some(hold) = self.try_hold(copying) {
                return hold;
            }
            changed.await;
        }
    }

    /// Held for the length of a real press.
    pub(crate) async fn press(&'static self) -> Hold {
        self.hold(false).await
    }

    /// Held while a copy is made; `None` when presses are still running after `wait`.
    async fn copying(&'static self, wait: Duration) -> Option<Hold> {
        tokio::time::timeout(wait, self.hold(true)).await.ok()
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut state = self.files.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.copying {
            state.copying = false;
        } else {
            state.presses -= 1;
        }
        drop(state);
        self.files.changed.notify_waiters();
    }
}
