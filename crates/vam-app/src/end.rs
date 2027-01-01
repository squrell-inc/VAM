//! How the program ends: with one answer and no more, also when the time is over while SQLite does
//! not come back (full-apps FA-R17), and when the code panics (FA-R6).

use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;
use std::time::Duration;

use vam_spec::app_core::CoreAnswer;

use crate::{Phase, Run};

/// How far past its time a request may run before the watchdog ends it. SQLite looks at the clock
/// between two steps of a statement, and one step, such as a LIKE on a long text, can take
/// minutes.
pub const WATCHDOG_EXTRA: Duration = Duration::from_millis(250);
/// How often the watchdog looks at the clock.
const WATCHDOG_LOOK: Duration = Duration::from_millis(10);
/// The one line that a panic puts on the error output. The panic's own message could quote the
/// request.
pub const COULD_NOT_FINISH: &str = "vam-app could not finish the request";

/// Has every panic of this process say [`COULD_NOT_FINISH`] and nothing else.
pub fn guard_panics() {
    // A line that can't be written can't be told either.
    std::panic::set_hook(Box::new(|_| {
        let _ = writeln!(std::io::stderr(), "{COULD_NOT_FINISH}");
    }));
}

/// Writes `answer` to the output, all of it in one piece.
fn print(answer: &CoreAnswer) -> bool {
    let Ok(text) = serde_json::to_vec(answer) else {
        return false;
    };
    let mut out = std::io::stdout().lock();
    out.write_all(&text).and_then(|()| out.flush()).is_ok()
}

/// Starts the watchdog of `run`, which ends the program when its time has been over for
/// [`WATCHDOG_EXTRA`] without an answer. It looks at the clock again and again, because a nearer
/// end is set and lifted while a request runs (FA-R69).
pub fn watch(run: Arc<Run>) -> std::io::Result<()> {
    std::thread::Builder::new().spawn(move || {
        while run.clock.late(WATCHDOG_EXTRA).is_none() {
            std::thread::sleep(WATCHDOG_LOOK);
        }
        run.time_is_over(|answer| {
            let code = i32::from(!print(answer));
            std::process::exit(code);
        });
    })?;
    Ok(())
}

/// Makes the answer of `run` and prints it, unless the watchdog was first. Gives the code that
/// the program ends with.
///
/// A panic of `make` gives no answer and code 2, as for a request that can't be used. A press or
/// a change that was saved by then is still answered as saved (FA-R15), without its data.
pub fn finish(run: &Run, make: impl FnOnce() -> CoreAnswer) -> u8 {
    let made = catch_unwind(AssertUnwindSafe(make));
    let Some(phase) = run.claim() else {
        // The watchdog was first; it ends the process once its answer is out.
        loop {
            std::thread::park();
        }
    };
    let answer = match (made, phase) {
        (Ok(answer), _) => answer,
        // All but the picture was done.
        (Err(_), Phase::Finished(answer)) => *answer,
        (Err(_), Phase::Saved { what, question }) => run.saved(
            &what,
            question.as_deref(),
            "the question could not be run",
            "Open the app again.",
        ),
        (Err(_), _) => return 2,
    };
    u8::from(!print(&answer))
}
