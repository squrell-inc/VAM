//! `vam-app`: one [`CoreRequest`] on stdin, one answer on stdout, then it is gone (full-apps
//! FA-R6). It is started with no environment and writes no value, file or row to a log.

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use vam_app::{end, Run};
use vam_spec::app_core::{CoreAsk, CoreRequest, MAX_REQUEST_BYTES};

/// The request on the input; `None` for one that can't be used.
fn read_request() -> Option<CoreRequest> {
    let mut input = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_REQUEST_BYTES as u64 + 1)
        .read_to_end(&mut input)
        .ok()?;
    if input.len() > MAX_REQUEST_BYTES {
        return None;
    }
    let request: CoreRequest = serde_json::from_slice(&input).ok()?;
    let data_folder = request.ask.data_folder();
    if data_folder.is_some_and(|folder| !Path::new(folder).is_absolute()) {
        return None;
    }
    // The machine fills in where a trial may copy to; without it the trial says there is no room.
    if let CoreAsk::Trial { copy_folder, .. } = &request.ask {
        if !copy_folder.is_empty() && !Path::new(copy_folder).is_absolute() {
            return None;
        }
    }
    // VAM makes the data folder, not the core: without it nothing can be written.
    if let CoreAsk::Prepare { data_folder, .. }
    | CoreAsk::Sample { data_folder }
    | CoreAsk::Press { data_folder, .. } = &request.ask
    {
        if !Path::new(data_folder).is_dir() {
            return None;
        }
    }
    Some(request)
}

fn main() -> ExitCode {
    end::guard_panics();
    let Some(request) = std::panic::catch_unwind(read_request).ok().flatten() else {
        // The reason could quote the request, which no log may hold.
        eprintln!("vam-app reads one request from its input");
        return ExitCode::from(2);
    };
    let limit = vam_app::time_limit(&request);
    let run = Arc::new(Run::new(limit));
    // Without the watchdog the time would not be kept, so nothing runs.
    if end::watch(run.clone()).is_err() {
        eprintln!("{}", end::COULD_NOT_FINISH);
        return ExitCode::from(2);
    }
    ExitCode::from(end::finish(&run, || vam_app::answer(&request, &run)))
}
