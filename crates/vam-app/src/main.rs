//! `vam-app`: one [`CoreRequest`] on stdin, one answer on stdout, then it is gone (full-apps
//! FA-R6). It is started with no environment and writes no value, file or row to a log.

use std::io::{Read, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use vam_app::Run;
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
    let data_folder = match &request.ask {
        CoreAsk::Check => None,
        CoreAsk::Look { data_folder }
        | CoreAsk::Prepare { data_folder }
        | CoreAsk::Press { data_folder, .. } => Some(data_folder),
    };
    if data_folder.is_some_and(|folder| !Path::new(folder).is_absolute()) {
        return None;
    }
    // VAM makes the data folder, not the core: without it nothing can be written.
    if let CoreAsk::Prepare { data_folder } | CoreAsk::Press { data_folder, .. } = &request.ask {
        if !Path::new(data_folder).is_dir() {
            return None;
        }
    }
    Some(request)
}

fn main() -> ExitCode {
    let Some(request) = read_request() else {
        // The reason could quote the request, which no log may hold.
        eprintln!("vam-app reads one request from its input");
        return ExitCode::from(2);
    };
    let run = Arc::new(Run::new(vam_app::time_limit(&request)));
    let answer = vam_app::answer(&request, &run);
    let mut out = std::io::stdout().lock();
    if serde_json::to_writer(&mut out, &answer).is_ok() && out.flush().is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
