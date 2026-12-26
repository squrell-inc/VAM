//! `vam-ask`: one [`AskInput`] on stdin, one [`AskAnswer`] on stdout, then it is gone
//! (agent-apps UA-R80 to UA-R99). `vam-runtime` starts it as the agent's user, with little memory
//! and no environment.

use std::io::{Read, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use vam_ask::Clock;
use vam_spec::app_ask::{AskAnswer, AskInput};

/// The query, the notes and three paths fit well inside.
const MAX_INPUT_BYTES: u64 = 1024 * 1024;
/// How far past its time a query may run before the watchdog ends it. SQLite looks at the clock
/// between two steps of a query, and one step, such as a LIKE on a long text, can take minutes.
const WATCHDOG_EXTRA: Duration = Duration::from_millis(250);

/// Whether an answer was printed or is being printed.
static ANSWERED: AtomicBool = AtomicBool::new(false);

fn print_once(answer: &AskAnswer) -> bool {
    if ANSWERED.swap(true, Ordering::SeqCst) {
        return false;
    }
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, answer).is_ok() && out.flush().is_ok()
}

fn main() -> ExitCode {
    let mut input = Vec::new();
    let read = std::io::stdin()
        .lock()
        .take(MAX_INPUT_BYTES)
        .read_to_end(&mut input);
    let input: AskInput = match read
        .map_err(|e| e.to_string())
        .and_then(|_| serde_json::from_slice(&input).map_err(|e| e.to_string()))
    {
        Ok(input) => input,
        Err(_) => {
            // The reason could quote the query, which no log may hold.
            eprintln!("vam-ask reads one request from its input; vam-runtime starts it");
            return ExitCode::from(2);
        }
    };
    let clock = Arc::new(Clock::new(Duration::from_millis(input.limit_ms)));
    let watched = clock.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(50));
        if let Some(late) = watched.late(WATCHDOG_EXTRA) {
            if print_once(&AskAnswer::Stopped(late.into())) {
                std::process::exit(0);
            }
            return;
        }
    });
    if print_once(&vam_ask::answer(&input, &clock)) {
        return ExitCode::SUCCESS;
    }
    // The watchdog was first; it ends the process once its answer is out.
    loop {
        std::thread::park();
    }
}
