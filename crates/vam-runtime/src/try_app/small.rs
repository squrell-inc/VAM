//! A test of an app made of files (full-apps FA4, FA-R90 to FA-R100): the files as they are now,
//! the core's check, the `page.json` that a publish would make, a first request on a copy of the
//! data, on no data or on the sample rows, and then each press. The core is the only program that
//! runs, under its locks, and it gets nothing but the copy's data folder (FA-R97).

use std::time::{Duration, Instant};

use serde_json::{Map, Value};
use vam_doc::app_page::{AppPageRequest, SmallPage};
use vam_spec::app_core::{code, CoreAsk, CorePart, CoreRequest};
use vam_spec::app_files::{App, Files};
use vam_spec::app_input::check_input;
use vam_spec::app_manifest::AppManifest;
use vam_spec::app_output::{clip_chars, read_answer, read_core, HandlerAnswer};
use vam_spec::app_output::{MAX_APP_MESSAGE_CHARS, MAX_MESSAGE_CHARS};
use vam_spec::small_app::{self, CheckFound, NotMade, ReadApp, CANT_RUN, NOT_CHECKED, TOO_BIG};
use vam_spec::v1::RunAppHandlerResponse;

use super::copy::{AppFolder, CopyStop, SmallCopy};
use super::report::{Press, Report};
use super::{
    claim, draw_page, left, Args, Data, LeaseSlot, PageCheck, Setting, WantedPress,
    MAX_INPUT_BYTES, MAX_TIMEOUT_SECS,
};

/// What is said when a test with a copy finds tables that don't fit the data (FA-R93).
const ADD_A_CHANGE: &str =
    "This is a copy of today's data. If you changed tables.sql, add a file in changes/.";
/// As vamd says it of a press.
const TOO_LONG_TO_READ: &str = "the app's answer is too long to read";
const OUT_OF_TEST_TIME: &str = "the test's own time ran out";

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
    /// Whether the test's own time was less than the kind of request may take.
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
struct Core<'a> {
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
        };
        let started = |group: u32| self.lease.running(group);
        let data = copy.map(|copy| &copy.folder);
        let response = crate::core_run::run_for_test(self.program, &request, data, &started).await;
        self.lease.running(0);
        Ok(Ran {
            response: response.map_err(|e| e.to_string())?,
            cut: time_left < limit,
            time,
        })
    }

    async fn draw(&self, manifest: &AppManifest, data: Value) -> PageCheck {
        let request = AppPageRequest {
            app: Some(SmallPage {
                files: self.files.clone(),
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
    let program = setting.core.as_deref().ok_or(CANT_RUN)?;

    // The files as they are now, and what the shared reader says of them (FA-R90, FA-R91).
    let folder = AppFolder::open(&setting.workspace, &args.dir)?;
    let (folder, raw) = tokio::task::spawn_blocking(move || {
        let raw = folder.small_files();
        (folder, raw)
    })
    .await
    .map_err(|e| super::machine_unavailable(&format!("the files were not read ({e})")))?;
    let raw = raw.map_err(|faults| small_app::refused(&faults))?;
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

    let (lease, hold) = claim(setting, deadline).await?;
    let Some(hold) = hold else {
        report.out_of_time(&args.presses);
        return Ok(report.text());
    };
    let made = {
        let scratch = setting.scratch.clone();
        let with_data = args.data == Data::Copy;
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
        let manifest = check(&core, &app).await?;
        let first = first_request(&core, args.data, &copy, data_folder).await?;
        Ok::<_, Stop>((manifest, first))
    };
    let (manifest, first) = match started.await {
        Ok(found) => found,
        Err(Stop::OutOfTime) => {
            report.out_of_time(&args.presses);
            return Ok(report.text());
        }
        Err(Stop::Error(text)) => return Err(text),
    };

    report.changes = first.changes;
    report.first_page(core.draw(&manifest, first.state.clone()).await);
    report.state = Some(first.state);
    for wanted in &args.presses {
        let tested = press(&core, &app, &manifest, &copy, data_folder, wanted).await?;
        report.push(tested.press);
        if let Some(fault) = tested.fault {
            report.page_after_press(PageCheck::Fault(fault));
        }
        if let Some(state) = tested.state {
            report.state = Some(state.clone());
            report.page_after_press(core.draw(&manifest, state).await);
        }
    }
    Ok(report.text())
}

/// The core's check and the `page.json` that a publish would make, with the words of a publish
/// for what is wrong (FA-R91).
async fn check(core: &Core<'_>, app: &App) -> Result<AppManifest, Stop> {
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
    let columns = match answered.and_then(|a| small_app::judge_check(app, &a)) {
        Some(CheckFound::Columns(columns)) => columns,
        Some(CheckFound::Wrong(lines)) => return Err(small_app::refused(&lines).into()),
        None => return Err(NOT_CHECKED.to_string().into()),
    };
    match small_app::made_page_json(app, &columns, MAX_TIMEOUT_SECS) {
        Ok((manifest, _)) => Ok(manifest),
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
        Data::Copy | Data::Empty => CoreAsk::Prepare { data_folder },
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
                state: small_app::page_data(state, &found.more),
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

/// What one press gave: its line in the answer, the data it left, or why its screen has none.
struct Tested {
    press: Press,
    state: Option<Value>,
    fault: Option<String>,
}

impl From<Press> for Tested {
    fn from(press: Press) -> Self {
        Self {
            press,
            state: None,
            fault: None,
        }
    }
}

/// One press: the values are checked as vamd checks them, then the core does it on the copy
/// (FA-R95). The error ends the whole test.
async fn press(
    core: &Core<'_>,
    app: &App,
    manifest: &AppManifest,
    copy: &SmallCopy,
    data_folder: &str,
    wanted: &WantedPress,
) -> Result<Tested, String> {
    let press = Press::new(&wanted.button);
    if left(core.deadline).is_zero() || core.lease.cancelled() {
        return Ok(press.result("not_run").into());
    }
    if !app.actions.iter().any(|a| a.name == wanted.button) {
        let names: Vec<&str> = app.actions.iter().map(|a| a.name.as_str()).collect();
        let why = format!("the app has: {}", names.join(", "));
        return Ok(press.result("no_such_button").long_message(&why).into());
    }
    if Value::Object(wanted.values.clone()).to_string().len() > MAX_INPUT_BYTES {
        let why = format!("the input is over {} KiB", MAX_INPUT_BYTES / 1024);
        return Ok(press.failed("input_too_large", &why).into());
    }
    let fields = manifest.value["actions"][&wanted.button].get("input");
    let values: Map<String, Value> = match check_input(fields, &wanted.values) {
        Ok(values) => values,
        Err(e) => {
            let press = press.result("value_refused").field(&e.field);
            return Ok(press.message(&e.message).into());
        }
    };
    let ask = CoreAsk::Press {
        data_folder: data_folder.to_string(),
        action: wanted.button.clone(),
        values,
    };
    let ran = core.ask(ask, Some(copy)).await?;
    Ok(judge(press.ran(), &ran))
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
            match state {
                Some(Value::Object(state)) => Tested {
                    press: press.message(result["message"].as_str().unwrap_or_default()),
                    state: Some(small_app::page_data(state, &found.more)),
                    fault: None,
                },
                // Saved, and a question failed after it: the words of a real press (FA-R44).
                _ => {
                    let words = small_app::saved_unseen(&found);
                    Tested {
                        press: press.message(&clip_chars(&words, MAX_MESSAGE_CHARS)),
                        state: None,
                        fault: Some(fault_lines(&found)).filter(|f| !f.is_empty()),
                    }
                }
            }
        }
        HandlerAnswer::Refused { code, message } => match code.as_str() {
            code::REFUSED => {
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
