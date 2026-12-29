//! What one request holds while it runs: its time, and how far a press has come.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rusqlite::Connection;
use vam_ask::Clock;

/// How far a request has come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Working,
    /// A press is saved. `question` is the one that runs now.
    Saved {
        message: String,
        question: Option<String>,
    },
    Answered,
}

pub struct Run {
    pub clock: Arc<Clock>,
    pub phase: Mutex<Phase>,
}

impl Run {
    pub fn new(limit: Duration) -> Self {
        Run {
            clock: Arc::new(Clock::new(limit)),
            phase: Mutex::new(Phase::Working),
        }
    }

    /// The only place that commits a press; `message` is what the press says once it is saved.
    pub fn commit(&self, conn: &Connection, message: String) -> rusqlite::Result<()> {
        conn.execute_batch("COMMIT")?;
        *self.phase.lock().unwrap_or_else(PoisonError::into_inner) = Phase::Saved {
            message,
            question: None,
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phase(run: &Run) -> Phase {
        run.phase
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[test]
    fn a_press_is_saved_only_when_the_commit_works() {
        let run = Run::new(Duration::from_secs(1));
        let conn = Connection::open_in_memory().unwrap();
        assert!(run.commit(&conn, "done".into()).is_err());
        assert_eq!(phase(&run), Phase::Working);
        conn.execute_batch("BEGIN").unwrap();
        run.commit(&conn, "done".into()).unwrap();
        assert_eq!(
            phase(&run),
            Phase::Saved {
                message: "done".into(),
                question: None
            }
        );
    }
}
