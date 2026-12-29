//! What one request holds while it runs: its time, and how far a press has come.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rusqlite::Connection;
use vam_ask::Clock;

use crate::open;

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
    pub fn commit(&self, conn: &mut Connection, message: String) -> rusqlite::Result<()> {
        open::commit(conn, &self.clock)?;
        *self.phase.lock().unwrap_or_else(PoisonError::into_inner) = Phase::Saved {
            message,
            question: None,
        };
        Ok(())
    }

    /// Notes the question that runs now, for a press that is saved.
    pub fn running(&self, name: &str) {
        let mut phase = self.phase.lock().unwrap_or_else(PoisonError::into_inner);
        if let Phase::Saved { question, .. } = &mut *phase {
            *question = Some(name.to_string());
        }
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
        let mut conn = Connection::open_in_memory().unwrap();
        assert!(run.commit(&mut conn, "done".into()).is_err());
        run.running("todos");
        assert_eq!(phase(&run), Phase::Working);
        conn.execute_batch("BEGIN").unwrap();
        run.commit(&mut conn, "done".into()).unwrap();
        assert_eq!(
            phase(&run),
            Phase::Saved {
                message: "done".into(),
                question: None
            }
        );
    }

    #[test]
    fn the_clock_is_not_looked_at_in_a_commit_and_is_again_after_it() {
        let run = Run::new(Duration::ZERO);
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE t (v); BEGIN; INSERT INTO t VALUES (1);")
            .unwrap();
        vam_ask::lock::watch(&mut conn, &run.clock).unwrap();
        run.commit(&mut conn, String::new()).unwrap();
        let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n)
                       SELECT count(*) FROM n";
        let e = conn.query_row(endless, [], |_| Ok(())).unwrap_err();
        assert_eq!(open::stopped(&e).0, Some("too_slow"));
    }
}
