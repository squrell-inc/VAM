//! `vam-app`, the core that runs an app made of files (full-apps FA-R6): it reads the files with
//! the shared reader of `vam-spec` and answers one request. Spec:
//! `spec/features/full-apps/1-the-core.md`.

mod answers;
pub mod check;
pub mod fault;
pub mod look;
pub mod open;
pub mod prepare;
pub mod press;
pub mod rows;
pub mod rule;
pub mod run;
pub mod values;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use vam_spec::app_core::{
    code, CoreAnswer, CoreAsk, CorePart, CoreRequest, CHECK_LIMIT, LOOK_LIMIT, PRESS_LIMIT,
};
use vam_spec::app_files::{self, App};

pub use run::{Phase, Run};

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
        Err(faults) => return answers::with_faults(faults),
    };
    match &request.ask {
        CoreAsk::Check => check(&app, run),
        CoreAsk::Look { data_folder } => look::look(&app, Path::new(data_folder), run),
        CoreAsk::Prepare { data_folder } => prepare::prepare(&app, Path::new(data_folder), run),
        CoreAsk::Press {
            data_folder,
            action,
            values,
        } => press::press(&app, Path::new(data_folder), action, values, run),
    }
}

fn check(app: &App, run: &Arc<Run>) -> CoreAnswer {
    let failed = match check::check(app, &run.clock) {
        Ok(Ok(columns)) => {
            return CoreAnswer {
                ok: true,
                core: Some(CorePart {
                    columns,
                    ..CorePart::default()
                }),
                ..CoreAnswer::default()
            }
        }
        Ok(Err(failed)) => failed,
        Err(e) => return answers::sqlite(&e),
    };
    // A check that ran out of time says nothing about the files.
    let late = failed
        .iter()
        .filter_map(|bad| bad.error.as_ref())
        .find(|e| open::stopped(e).0 == Some(code::TOO_SLOW));
    match late {
        Some(late) => answers::sqlite(late),
        None => answers::with_faults(fault::listed(
            failed.into_iter().map(|bad| bad.fault).collect(),
        )),
    }
}
