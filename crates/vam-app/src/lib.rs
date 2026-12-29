//! `vam-app`, the core that runs an app made of files (full-apps FA-R6): it reads the files with
//! the shared reader of `vam-spec` and answers one request. Spec:
//! `spec/features/full-apps/1-the-core.md`.
//!
//! So far it answers a look of an `app.db` that is there; a check, a prepare and a press say that
//! this build can't do them.

pub mod open;
pub mod rows;
pub mod rule;
pub mod run;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use vam_spec::app_core::{
    code, CoreAnswer, CoreAsk, CoreError, CorePart, CoreRequest, Fault, CHECK_LIMIT, LOOK_LIMIT,
    PRESS_LIMIT,
};
use vam_spec::app_files::{self, App};

pub use run::{Phase, Run};

/// The app's database, inside the data folder.
const DATABASE: &str = "app.db";

/// The time of `request`: what its kind may take, or less if it says so (FA-R16).
pub fn time_limit(request: &CoreRequest) -> Duration {
    let most = match request.ask {
        CoreAsk::Check => CHECK_LIMIT,
        CoreAsk::Look { .. } | CoreAsk::Prepare { .. } => LOOK_LIMIT,
        CoreAsk::Press { .. } => PRESS_LIMIT,
    };
    most.min(Duration::from_millis(request.limit_ms))
}

/// Answers one request. `run` holds its clock.
pub fn answer(request: &CoreRequest, run: &Arc<Run>) -> CoreAnswer {
    let app = match app_files::read(&request.files) {
        Ok(app) => app,
        Err(faults) => return with_faults(faults),
    };
    match &request.ask {
        CoreAsk::Look { data_folder } => look(&app, Path::new(data_folder), run),
        CoreAsk::Check => not_yet("check an app"),
        CoreAsk::Prepare { .. } => not_yet("make the tables"),
        CoreAsk::Press { .. } => not_yet("press an action"),
    }
}

fn look(app: &App, data_folder: &Path, run: &Arc<Run>) -> CoreAnswer {
    let conn = match open::read_only(&data_folder.join(DATABASE), &run.clock) {
        Ok(conn) => conn,
        Err(e) => return failed(open::stopped(&e), code::REFUSED),
    };
    match rows::run(&conn, &app.questions) {
        Ok(state) => CoreAnswer {
            ok: true,
            state: Some(state),
            ..CoreAnswer::default()
        },
        Err(e) => match open::stopped(&e.error) {
            (None, _) => with_faults(vec![e.fault]),
            stopped => failed(stopped, code::APP_FAULTS),
        },
    }
}

/// An answer with an `error`, and no data.
fn error(code: &str, message: String) -> CoreAnswer {
    CoreAnswer {
        error: Some(CoreError {
            code: code.to_string(),
            message,
        }),
        ..CoreAnswer::default()
    }
}

/// The answer for an error of SQLite; `otherwise` is its code when it has none of its own.
fn failed((code, message): (Option<&str>, String), otherwise: &str) -> CoreAnswer {
    error(code.unwrap_or(otherwise), message)
}

fn with_faults(faults: Vec<Fault>) -> CoreAnswer {
    let message = faults.first().map(Fault::to_string).unwrap_or_default();
    CoreAnswer {
        core: Some(CorePart {
            faults,
            ..CorePart::default()
        }),
        ..error(code::APP_FAULTS, message)
    }
}

fn not_yet(what: &str) -> CoreAnswer {
    error(
        code::REFUSED,
        format!("this build of vam-app can't {what} yet; nothing was changed"),
    )
}
