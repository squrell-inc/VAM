//! `vam-app`, the core that runs an app made of files (full-apps FA-R6): it reads the files with
//! the shared reader of `vam-spec` and answers one request. Spec:
//! `spec/features/full-apps/1-the-core.md`.

mod answers;
pub mod changes;
pub mod check;
pub mod compare;
pub mod counts;
pub mod end;
pub mod fault;
pub mod logic;
pub mod look;
pub mod open;
pub mod place;
pub mod prepare;
pub mod press;
mod reading;
pub mod rows;
pub mod rule;
pub mod run;
pub mod sample;
pub mod steps;
pub mod trial;
pub mod values;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use vam_spec::app_core::{
    code, By, CoreAnswer, CoreAsk, CorePart, CoreRequest, OldTables, LOOK_LIMIT, MAX_ANSWER_BYTES,
};
use vam_spec::app_files::{self, App};
use vam_spec::app_place::At;

pub use run::{Phase, Run, Saved};

use check::Checked;
use rows::Sizes;

/// The time of `request`: what its kind may take, or less if it says so (FA-R16).
pub fn time_limit(request: &CoreRequest) -> Duration {
    let most = request.ask.limit();
    most.min(Duration::from_millis(request.limit_ms))
}

/// Answers one request. `run` holds its clock.
pub fn answer(request: &CoreRequest, run: &Arc<Run>) -> CoreAnswer {
    let app = match app_files::read(&request.files) {
        Ok(app) => app,
        Err(faults) => return answers::with_faults(faults),
    };
    run.note_questions(&app.questions, &app.readings);
    open::without_values(request.no_values, || asked(&app, &request.ask, run))
}

fn asked(app: &App, ask: &CoreAsk, run: &Arc<Run>) -> CoreAnswer {
    match ask {
        CoreAsk::Check { old } => check(app, old.as_ref(), run),
        CoreAsk::Trial {
            data_folder,
            copy_folder,
            at,
        } => placed(app, at.as_ref(), |place| {
            trial::trial(app, Path::new(data_folder), copy_folder, place, run)
        }),
        CoreAsk::Look { data_folder, at } => placed(app, at.as_ref(), |place| {
            look::look(app, Path::new(data_folder), place, run)
        }),
        CoreAsk::Prepare { data_folder, at } => placed(app, at.as_ref(), |place| {
            // With no change missing it has the time of a look; `changes::run` lifts that
            // (FA-R69).
            run.end_within(LOOK_LIMIT);
            prepare::prepare(app, Path::new(data_folder), place, run)
        }),
        CoreAsk::Sample { data_folder } => placed(app, None, |place| {
            sample::sample(app, Path::new(data_folder), place, run)
        }),
        CoreAsk::Press {
            data_folder,
            action,
            values,
            by,
            at,
            person,
        } => {
            // Without it, logic holds the presser to what an agent may.
            let by = by.unwrap_or(By::Agent);
            let person = person.as_deref();
            placed(app, at.as_ref(), |place| {
                let folder = Path::new(data_folder);
                press::press(app, folder, action, values, (by, person), place, run)
            })
        }
    }
}

/// Answers with the place that `at` names. One that the files don't know is refused before
/// anything is opened.
fn placed(
    app: &App,
    at: Option<&At>,
    then: impl FnOnce(Option<&place::Place>) -> CoreAnswer,
) -> CoreAnswer {
    match place::resolve(app, at) {
        Ok(place) => then(place.as_ref()),
        Err(words) => answers::failed(code::REFUSED, words),
    }
}

fn check(app: &App, old: Option<&OldTables>, run: &Arc<Run>) -> CoreAnswer {
    match check::check(app, old, run) {
        Ok(Ok(Checked::Columns(columns, shapes, tried))) => {
            let answer = CoreAnswer {
                ok: true,
                core: Some(CorePart {
                    columns,
                    shapes,
                    tried,
                    ..CorePart::default()
                }),
                ..CoreAnswer::default()
            };
            within(app, answer)
        }
        Ok(Ok(Checked::TooMuch(fault))) => answers::failed(code::TOO_MUCH_DATA, fault.to_string()),
        Ok(Err(faults)) => answers::with_faults(faults),
        Err(e) => answers::sqlite(&e),
    }
}

/// The answer of a check, unless all of it is over the size that an answer may have.
fn within(app: &App, mut answer: CoreAnswer) -> CoreAnswer {
    if rows::json_size(&answer) <= MAX_ANSWER_BYTES {
        return answer;
    }
    // The HTML parts are then tried with no rows of the sample.
    if let Some(core) = &mut answer.core {
        core.tried.truncate(1);
    }
    if rows::json_size(&answer) <= MAX_ANSWER_BYTES {
        return answer;
    }
    // Without its shapes a page may name any field.
    if let Some(core) = &mut answer.core {
        core.tried.clear();
        core.shapes.clear();
    }
    if rows::json_size(&answer) <= MAX_ANSWER_BYTES {
        return answer;
    }
    let mut sizes = Sizes::default();
    let columns = answer.core.iter().flat_map(|core| &core.columns);
    for (name, columns) in columns {
        if let Some(question) = app.questions.iter().find(|q| q.name == *name) {
            sizes.add_question(question, rows::json_size(columns));
        }
    }
    answers::failed(code::TOO_MUCH_DATA, sizes.too_much().to_string())
}
