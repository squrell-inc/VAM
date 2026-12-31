//! A test of an app made of files (full-apps FA4, FA-R90 to FA-R100): the files as they are now,
//! the core's check, the `page.json` that a publish would make, a first request on a copy of the
//! data, on no data or on the sample rows, and then each press. The core is the only program that
//! runs, under its locks, and it gets nothing but the copy's data folder (FA-R97).

use std::time::{Duration, Instant};

use serde_json::{Map, Value};
use vam_doc::app_page::{AppPageRequest, SmallPage};
use vam_spec::app_core::{code, By, CoreAsk, CorePart, CoreRequest};
use vam_spec::app_files::{App, Files};
use vam_spec::app_input::check_input;
use vam_spec::app_manifest::AppManifest;
use vam_spec::app_output::{clip_chars, read_answer, read_core, HandlerAnswer};
use vam_spec::app_output::{MAX_APP_MESSAGE_CHARS, MAX_MESSAGE_CHARS};
use vam_spec::app_place::{self, At};
use vam_spec::small_app::{self, CheckFound, NotMade, ReadApp, CANT_RUN, NOT_CHECKED, TOO_BIG};
use vam_spec::v1::RunAppHandlerResponse;

use super::copy::{has_data, AppFolder, CopyStop, SmallCopy};
use super::report::{Press, Report};
use super::walk::Walk;
use super::{
    draw_page, hold_files, left, sweep_slot, Args, Data, LeaseSlot, PageCheck, Setting, Shown,
    WantedPress, MAX_INPUT_BYTES, MAX_TIMEOUT_SECS,
};

/// What is said when a test with a copy finds tables that don't fit the data (FA-R93).
const ADD_A_CHANGE: &str =
    "This is a copy of today's data. If you changed tables.sql, add a file in changes/.";
/// As vamd says it of a press.
const TOO_LONG_TO_READ: &str = "the app's answer is too long to read";
const OUT_OF_TEST_TIME: &str = "the test's own time ran out";
/// Most of the text of a tool error: the faults of many files, each with long words.
const MAX_ERROR_CHARS: usize = 16 * 1024;

/// Why a step before the presses did not give what the test needs.
enum Stop {
    /// The test's own time is over: every press is `not_run` (FA-R93).
    OutOfTime,
    /// The text of a tool error.
    Error(String),
}

impl From<String> for Stop {
    fn from(text: String) -> Self {
        Self::Error(text)
    }
}

/// One answer of the core.
struct Ran {
    response: RunAppHandlerResponse,
    /// Whether the test's own time is what ended the request: it was less than the kind may take,
    /// and the request used all of it. The core ends some sooner by itself (FA-R69).
    cut: bool,
    /// The time the request had.
    time: Duration,
}

/// What the first request found: the first screen and the change files that ran.
struct First {
    state: Value,
    changes: Vec<String>,
}

/// The parts that every request to the core has.
/// The data of the core's check, which HTML parts are also tried with (full-apps FA-R322).
type Tried = Vec<serde_json::Map<String, Value>>;

pub(super) struct Core<'a> {
    setting: &'a Setting<'a>,
    program: &'a std::path::Path,
    files: Files,
    deadline: Instant,
    lease: &'a LeaseSlot,
}

impl Core<'_> {
    /// Sends one request, with the smaller of its kind's time and what is left of the test. The
    /// error means that the core could not be started under its locks.
    async fn ask(&self, ask: CoreAsk, copy: Option<&SmallCopy>) -> Result<Ran, String> {
        let limit = ask.limit();
        let time_left = left(self.deadline);
        let time = limit.min(time_left);
        let request = CoreRequest {
            files: self.files.clone(),
            ask,
            limit_ms: time.as_millis() as u64,
            no_values: false,
        };
        let started = |group: u32| self.lease.running(group);
        let data = copy.map(|copy| &copy.folder);
        let since = Instant::now();
        let response = crate::core_run::run_for_test(self.program, &request, data, &started).await;
        self.lease.running(0);
        Ok(Ran {
            response: response.map_err(|e| e.to_string())?,
            cut: time_left < limit && since.elapsed().as_millis() >= time.as_millis(),
            time,
        })
    }

    /// Checks and draws the screen at `at`, or the first one, with its `data`.
    pub(super) async fn draw(
        &self,
        manifest: &AppManifest,
        tried: &Tried,
        data: Value,
        at: Option<At>,
    ) -> (PageCheck, Option<Shown>) {
        let request = AppPageRequest {
            app: Some(SmallPage {
                files: self.files.clone(),
                tried: tried.clone(),
                at: at.and_then(|at| serde_json::to_value(at).ok()),
            }),
            dir: String::new(),
            files: Vec::new(),
            program: String::new(),
            manifest: manifest.value.clone(),
            data: Some(data),
        };
        draw_page(self.setting, self.deadline, self.lease, request).await
    }

    fn stopped(&self) -> Result<(), String> {
        match self.lease.cancelled() {
            true => Err("the run was stopped".to_string()),
            false => Ok(()),
        }
    }
}

/// The test of the app in `args.dir`. The error is the text of a tool error: nothing was pressed.
pub(super) async fn run(
    args: &Args,
    setting: &Setting<'_>,
    deadline: Instant,
) -> Result<String, String> {
    tested(args, setting, deadline)
        .await
        .map_err(|text| clip_chars(&text, MAX_ERROR_CHARS))
}

async fn tested(args: &Args, setting: &Setting<'_>, deadline: Instant) -> Result<String, String> {
    let program = setting.core.as_deref().ok_or(CANT_RUN)?;

    // The files as they are now, and what the shared reader says of them (FA-R90, FA-R91).
    let folder = AppFolder::open(&setting.workspace, &args.dir)?;
    let (folder, raw) = tokio::task::spawn_blocking(move || {
        let raw = folder.small_files(deadline);
        (folder, raw)
    })
    .await
    .map_err(|e| super::machine_unavailable(&format!("the files were not read ({e})")))?;
    let raw = match raw {
        Ok(raw) => raw,
        // The buttons are not known yet.
        Err(_) if left(deadline).is_zero() => {
            let mut report = Report::new(Vec::new());
            report.out_of_time(&args.presses);
            return Ok(report.text());
        }
        Err(faults) => return Err(small_app::refused(&faults)),
    };
    let ReadApp { files, app } =
        small_app::read_app(raw).map_err(|faults| small_app::refused(&faults))?;
    let app = app.map_err(|faults| small_app::refused(&faults))?;
    if args.data == Data::Sample && !files.contains_key("sample.sql") {
        return Err(format!(
            "{} has no sample.sql. Write it, or test with `empty`",
            args.dir.join("/")
        ));
    }
    let actions = app.actions.iter().map(|action| action.name.clone());
    let mut report = Report::new(actions.collect());

    let lease = sweep_slot(setting).await;
    // Only a test that reads data keeps real presses waiting. Data that appears after this look
    // is not copied.
    let with_data = args.data == Data::Copy && has_data(&folder);
    let hold = match with_data {
        true => match hold_files(setting, deadline, &lease).await? {
            Some(hold) => Some(hold),
            None => {
                report.out_of_time(&args.presses);
                return Ok(report.text());
            }
        },
        false => None,
    };
    let made = {
        let scratch = setting.scratch.clone();
        let stop_at = deadline.min(Instant::now() + setting.limits.copy);
        tokio::task::spawn_blocking(move || {
            SmallCopy::make(&folder, with_data, &scratch, stop_at, hold)
        })
        .await
        .map_err(|e| super::machine_unavailable(&format!("the copy stopped ({e})")))?
    };
    let copy = match made {
        Ok(copy) => copy,
        Err(CopyStop::OutOfTime) if left(deadline).is_zero() => {
            report.out_of_time(&args.presses);
            return Ok(report.text());
        }
        Err(CopyStop::OutOfTime) => return Err(CopyStop::SmallDataSlow.text(setting.limits.copy)),
        Err(stop) => return Err(stop.text(setting.limits.copy)),
    };
    let data_folder = copy.path.to_str().ok_or_else(|| {
        super::machine_unavailable("the path of the copy's data folder is not UTF-8")
    })?;

    let core = Core {
        setting,
        program,
        files,
        deadline,
        lease: &lease,
    };
    let started = async {
        let (manifest, tried) = check(&core, &app).await?;
        let first = first_request(&core, args.data, &copy, data_folder).await?;
        Ok::<_, Stop>((manifest, tried, first))
    };
    let (manifest, tried, first) = match started.await {
        Ok(found) => found,
        Err(Stop::OutOfTime) => {
            report.out_of_time(&args.presses);
            return Ok(report.text());
        }
        Err(Stop::Error(text)) => return Err(text),
    };

    report.changes = first.changes;
    let (page, shown) = core
        .draw(&manifest, &tried, first.state.clone(), None)
        .await;
    // HTML parts are tried with the check's data once, at the first drawing that passes.
    let none = Tried::new();
    let tried = match page {
        PageCheck::Opens | PageCheck::Warned(_) => &none,
        _ => &tried,
    };
    report.first_page(page.clone());
    report.state = Some(first.state);
    let mut test = Test {
        core: &core,
        app: &app,
        manifest: &manifest,
        tried,
        copy: &copy,
        data_folder,
        on_first: shown.as_ref().map(|shown| shown.actions.clone()),
    };
    let mut walk = Walk::new(&app, &manifest, setting.limits.walk);
    walk.pass(&test, &page, shown).await;
    for wanted in &args.presses {
        test.entry(wanted, &mut report).await?;
    }
    if report.ran_any() {
        walk.again(&test).await;
    }
    walk.tell(&mut report);
    Ok(report.text())
}

/// What opening a screen gave.
pub(super) enum Opened {
    Data(Value),
    Gone,
    OutOfTime,
    Failed(String),
}

/// The entries of a test, one after another on the copy.
pub(super) struct Test<'a> {
    pub(super) core: &'a Core<'a>,
    app: &'a App,
    pub(super) manifest: &'a AppManifest,
    pub(super) tried: &'a Tried,
    copy: &'a SmallCopy,
    data_folder: &'a str,
    /// What the first screen can send with the data as it is; `None` until it is drawn again.
    on_first: Option<Vec<String>>,
}

impl Test<'_> {
    /// One entry: a press, from a place or from the first screen, or only the opening of a place
    /// (full-apps FA-R394). The error ends the whole test.
    async fn entry(&mut self, wanted: &WantedPress, report: &mut Report) -> Result<(), String> {
        let mut press = Press::new(&wanted.button);
        if left(self.core.deadline).is_zero() || self.core.lease.cancelled() {
            report.push(press.result("not_run"));
            return Ok(());
        }
        let opens = wanted.button.is_empty();
        let values = match opens {
            true => Map::new(),
            false => match allowed(self.app, self.manifest, wanted) {
                Ok(values) => values,
                Err(refused) => {
                    report.push(*refused);
                    return Ok(());
                }
            },
        };
        let routes = &self.manifest.value;
        let at = match wanted.at.as_ref().map(|at| app_place::check(routes, at)) {
            None => None,
            Some(Ok(at)) => Some(at),
            Some(Err(wrong)) => {
                let press = press.result("value_refused").field(&wrong.field);
                report.push(press.message(&wrong.words));
                return Ok(());
            }
        };
        let tested = if opens {
            judge(press, &self.look(at.clone()).await?)
        } else {
            if !self.on_screen(at.as_ref(), &wanted.button).await? {
                press.not_on_screen();
            }
            let ask = CoreAsk::Press {
                data_folder: self.data_folder.to_string(),
                action: wanted.button.clone(),
                values,
                // A test is the agent's press (FA-R283).
                by: Some(By::Agent),
                at: at.clone(),
                person: Some(self.core.setting.person.to_string()).filter(|name| !name.is_empty()),
            };
            let ran = self.core.ask(ask, Some(self.copy)).await?;
            self.on_first = None;
            judge(press.ran(), &ran)
        };

        // Where the data is that came back: where the press was sent from, or where `app.go`
        // went, which counts only if it passes the check of a sent place.
        let place = match tested.went {
            false => Some(at.clone()),
            true => tested
                .at
                .and_then(|to| serde_json::to_value(to).ok())
                .and_then(|to| app_place::check(routes, &to).ok())
                .map(Some),
        };
        let mut press = tested.press;
        if let Some(from) = at.as_ref().filter(|_| press.worked()) {
            report.tried(&from.screen);
        }
        if at.is_some() && press.worked() && !press.is_gone() {
            if let Some(Some(place)) = &place {
                press.at(place);
            }
        }
        report.push(press);
        if let Some(fault) = tested.fault {
            report.page_after_press(PageCheck::Fault(fault));
        }
        if let Some(state) = tested.state {
            report.state = Some(state.clone());
            if let Some(place) = place {
                let first = place.is_none();
                let (page, shown) = self
                    .core
                    .draw(self.manifest, self.tried, state, place)
                    .await;
                if first {
                    self.on_first = shown.map(|shown| shown.actions);
                }
                report.page_after_press(page);
            }
        }
        Ok(())
    }

    /// One screen for the walk: its data, or why it has none. `by` ends it.
    pub(super) async fn open(&self, at: Option<At>, by: Instant) -> Opened {
        let core = Core {
            files: self.core.files.clone(),
            deadline: by.min(self.core.deadline),
            ..*self.core
        };
        let ask = CoreAsk::Look {
            data_folder: self.data_folder.to_string(),
            at,
        };
        let ran = match core.ask(ask, Some(self.copy)).await {
            Ok(ran) => ran,
            Err(why) => return Opened::Failed(why),
        };
        let tested = judge(Press::new(""), &ran);
        match tested.state {
            Some(state) => Opened::Data(state),
            None if tested.press.is_gone() => Opened::Gone,
            None if ran.cut => Opened::OutOfTime,
            None => Opened::Failed(tested.press.why()),
        }
    }

    async fn look(&self, at: Option<At>) -> Result<Ran, String> {
        let ask = CoreAsk::Look {
            data_folder: self.data_folder.to_string(),
            at,
        };
        self.core.ask(ask, Some(self.copy)).await
    }

    /// Whether the screen at `at`, or the first one, has `button`. True when that can't be told:
    /// an app without screens, a record that is gone, a screen with a fault.
    async fn on_screen(&mut self, at: Option<&At>, button: &str) -> Result<bool, String> {
        if self.manifest.value.get("screens").is_none() {
            return Ok(true);
        }
        let known = at.is_none().then(|| self.on_first.clone()).flatten();
        let shown = match known {
            Some(shown) => Some(shown),
            None => {
                let looked = judge(Press::new(""), &self.look(at.cloned()).await?);
                let shown = match looked.state {
                    Some(state) => {
                        let at = at.cloned();
                        let drawn = self.core.draw(self.manifest, self.tried, state, at).await;
                        drawn.1.map(|shown| shown.actions)
                    }
                    None => None,
                };
                if at.is_none() {
                    self.on_first.clone_from(&shown);
                }
                shown
            }
        };
        Ok(shown.is_none_or(|shown| shown.iter().any(|name| name == button)))
    }
}

/// The core's check and the `page.json` that a publish would make, with the words of a publish
/// for what is wrong (FA-R91).
async fn check(core: &Core<'_>, app: &App) -> Result<(AppManifest, Tried), Stop> {
    core.stopped()?;
    if left(core.deadline).is_zero() {
        return Err(Stop::OutOfTime);
    }
    let ran = core.ask(CoreAsk::Check { old: None }, None).await?;
    core.stopped()?;
    let answered = small_app::answered(&ran.response).ok();
    let late = ran.response.timed_out
        || answered
            .as_ref()
            .and_then(|a| a.answer.error.as_ref())
            .is_some_and(|e| e.code == code::TOO_SLOW);
    if ran.cut && late {
        return Err(Stop::OutOfTime);
    }
    let shapes = answered
        .as_ref()
        .map(|a| small_app::trusted_shapes(app, a))
        .unwrap_or_default();
    let tried = answered
        .as_ref()
        .map(|a| a.core.tried.clone())
        .unwrap_or_default();
    let columns = match answered.and_then(|a| small_app::judge_check(app, &a)) {
        Some(CheckFound::Columns(columns)) => columns,
        Some(CheckFound::Wrong(lines)) => return Err(small_app::refused(&lines).into()),
        None => return Err(NOT_CHECKED.to_string().into()),
    };
    match small_app::made_page_json(app, &columns, &shapes, MAX_TIMEOUT_SECS) {
        Ok((manifest, _)) => Ok((manifest, tried)),
        Err(NotMade::TooBig) => Err(TOO_BIG.to_string().into()),
        Err(NotMade::Broken(why)) => Err(format!("page_not_saved: {why}").into()),
    }
}

/// The request that gives the first screen (FA-R93, FA-R94, FA-R100).
async fn first_request(
    core: &Core<'_>,
    data: Data,
    copy: &SmallCopy,
    data_folder: &str,
) -> Result<First, Stop> {
    core.stopped()?;
    if left(core.deadline).is_zero() {
        return Err(Stop::OutOfTime);
    }
    let data_folder = data_folder.to_string();
    let ask = match data {
        Data::Sample => CoreAsk::Sample { data_folder },
        Data::Copy | Data::Empty => CoreAsk::Prepare {
            data_folder,
            at: None,
        },
    };
    let ran = core.ask(ask, Some(copy)).await?;
    core.stopped()?;
    let found = read_core(&ran.response).unwrap_or_default();
    let failed = |code: &str, words: &str| {
        let words = clip_chars(words, MAX_APP_MESSAGE_CHARS);
        let words = words.trim_end_matches('.');
        Stop::Error(format!("{code}: {words}; no button was pressed"))
    };
    Err(match read_answer(&ran.response) {
        HandlerAnswer::Worked {
            state: Some(Value::Object(state)),
            ..
        } => {
            return Ok(First {
                state: small_app::page_data(state, &found.more, &found.pages),
                changes: found.changes,
            })
        }
        // The changes ran, and a question failed on the data after them.
        HandlerAnswer::Worked { .. } if !found.faults.is_empty() => {
            failed(code::APP_FAULTS, &fault_lines(&found))
        }
        HandlerAnswer::Worked { .. } => failed("handler_bad_output", "the answer has no data"),
        HandlerAnswer::Refused { code, .. } if code == code::TOO_SLOW && ran.cut => Stop::OutOfTime,
        HandlerAnswer::Refused { code, message } => match failed(&code, &message) {
            Stop::Error(text) if data == Data::Copy && code == code::APP_FAULTS => {
                Stop::Error(format!("{text}. {ADD_A_CHANGE}"))
            }
            stop => stop,
        },
        HandlerAnswer::TimedOut if ran.cut => Stop::OutOfTime,
        HandlerAnswer::OutputTooLarge => failed("handler_bad_output", TOO_LONG_TO_READ),
        broken => {
            let why = broken.error_text(ran.time.as_secs()).unwrap_or_default();
            let code = match broken {
                HandlerAnswer::TimedOut => code::TOO_SLOW,
                _ => broken.error_code().unwrap_or_default(),
            };
            failed(code, &why)
        }
    })
}

fn fault_lines(core: &CorePart) -> String {
    let lines: Vec<String> = core.faults.iter().map(ToString::to_string).collect();
    lines.join("\n")
}

/// What one entry gave: its line in the answer, the data it left, or why its screen has none.
struct Tested {
    press: Press,
    state: Option<Value>,
    fault: Option<String>,
    /// `app.go` went elsewhere (FA-R289), to `at` as the core says.
    went: bool,
    at: Option<At>,
}

impl From<Press> for Tested {
    fn from(press: Press) -> Self {
        Self {
            press,
            state: None,
            fault: None,
            went: false,
            at: None,
        }
    }
}

/// `message` with what became of the screen, which stays whole when the message is long.
fn with_screen(message: &str, screen: Option<&str>) -> String {
    let Some(screen) = screen else {
        return message.to_string();
    };
    let room = MAX_MESSAGE_CHARS.saturating_sub(screen.chars().count() + 2);
    let message = clip_chars(message, room);
    match message.trim_end_matches('.') {
        "" => screen.to_string(),
        said => format!("{said}. {screen}"),
    }
}

/// The values of a press, checked as vamd checks them (FA-R95), or the line that refuses it.
fn allowed(
    app: &App,
    manifest: &AppManifest,
    wanted: &WantedPress,
) -> Result<Map<String, Value>, Box<Press>> {
    let press = Press::new(&wanted.button);
    if manifest.effects.contains(&wanted.button) {
        let why = "it calls a connected tool, which a test does not do";
        return Err(press.result("connected_tool").message(why).into());
    }
    if !app.actions.iter().any(|a| a.name == wanted.button) {
        let actions = app.actions.iter().map(|a| a.name.as_str());
        let tools = manifest.effects.iter().map(String::as_str);
        let names: Vec<&str> = actions.chain(tools).collect();
        let why = format!("the app has: {}", names.join(", "));
        return Err(press.result("no_such_button").long_message(&why).into());
    }
    if Value::Object(wanted.values.clone()).to_string().len() > MAX_INPUT_BYTES {
        let why = format!("the input is over {} KiB", MAX_INPUT_BYTES / 1024);
        return Err(press.failed("input_too_large", &why).into());
    }
    let fields = manifest.value["actions"][&wanted.button].get("input");
    check_input(fields, &wanted.values).map_err(|e| {
        let press = press.result("value_refused").field(&e.field);
        press.message(&e.message).into()
    })
}

/// The result of a press from the core's answer, by the table of FA-R95.
fn judge(press: Press, ran: &Ran) -> Tested {
    let response = &ran.response;
    let timed_out = |press: Press, why: &str| {
        let why = if ran.cut { OUT_OF_TEST_TIME } else { why };
        let press = press.result("timed_out").core_message(why);
        press.error_output(&response.stderr_tail).into()
    };
    let failed = |press: Press, code: &str, why: &str| {
        let press = press.result("failed").error(code).core_message(why);
        press.error_output(&response.stderr_tail).into()
    };
    match read_answer(response) {
        HandlerAnswer::Worked { result, state } => {
            let found = read_core(response).unwrap_or_default();
            let press = press.result("worked");
            // What the press says of the screen, when it is not the first one any more.
            let screen = match &found.at {
                _ if found.gone => Some("The record is not there".to_string()),
                Some(at) if found.went => Some(format!("It opened the screen `{}`", at.screen)),
                _ => None,
            };
            let said = |words: &str| with_screen(words, screen.as_deref());
            let message = result["message"].as_str().unwrap_or_default();
            let press = if found.gone { press.gone() } else { press };
            let (went, at) = (found.went, found.at.clone());
            let tested = match state {
                Some(Value::Object(state)) if !found.gone => Tested {
                    press: press.message(&said(message)),
                    state: Some(small_app::page_data(state, &found.more, &found.pages)),
                    fault: None,
                    went: false,
                    at: None,
                },
                // Saved, and there is no record to show (FA-R259).
                _ if found.gone => press.message(&said(message)).into(),
                // Saved, and a question failed after it: the words of a real press (FA-R44).
                _ => {
                    let words = small_app::saved_unseen(&found);
                    Tested {
                        press: press.message(&said(&words)),
                        state: None,
                        fault: Some(fault_lines(&found)).filter(|f| !f.is_empty()),
                        went: false,
                        at: None,
                    }
                }
            };
            Tested { went, at, ..tested }
        }
        HandlerAnswer::Refused { code, message } => match code.as_str() {
            code::NOT_THERE => press.result("worked").gone().into(),
            code::REFUSED | code::STOPPED => {
                let press = press.result("app_refused").error(&code);
                press.core_message(&message).into()
            }
            code::TOO_SLOW => timed_out(press, &message),
            // `app_faults`, `too_much_data`, `damaged`, `busy`, and any that VAM doesn't know.
            _ => failed(press, &code, &message),
        },
        HandlerAnswer::TimedOut => {
            let why = HandlerAnswer::TimedOut.error_text(ran.time.as_secs());
            timed_out(press, &why.unwrap_or_default())
        }
        HandlerAnswer::OutputTooLarge => failed(press, "handler_bad_output", TOO_LONG_TO_READ),
        broken => {
            let why = broken.error_text(ran.time.as_secs()).unwrap_or_default();
            failed(press, broken.error_code().unwrap_or_default(), &why)
        }
    }
}
