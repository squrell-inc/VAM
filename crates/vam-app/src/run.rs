//! What one request holds while it runs: its time, and how far it has come with what it saves.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use rusqlite::{ffi, Connection};
use vam_ask::Clock;
use vam_spec::app_core::{code, CoreAnswer};
use vam_spec::app_files::{Question, Reading};

use crate::{answers, logic, open, place};

/// How far a request has come.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Working,
    /// Something is saved. `question` is the one that runs now.
    Saved {
        what: Saved,
        question: Option<String>,
    },
    /// The answer is finished and kept, while the picture that it can do without is worked out.
    Finished(Box<CoreAnswer>),
    Answered,
}

/// What a request has saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    /// A press, with what it says once it is saved.
    Press(String),
    /// The change files that a prepare has run, by name (FA-R67).
    Changes(Vec<String>),
}

/// `phase` is the lock between a commit and the watchdog (FA-R17). A commit holds it from before
/// `COMMIT` until what it saved is `Saved`, the watchdog holds it from its look at the phase until
/// the program has ended, and whoever answers sets `Answered` under it.
pub struct Run {
    pub clock: Arc<Clock>,
    pub phase: Mutex<Phase>,
    /// The time of the whole request.
    limit: Duration,
    /// The change files that passed on the copy of a trial.
    passed: OnceLock<Vec<String>>,
    /// Each question and reading logic with its file and line, for an answer that is given in
    /// their place.
    questions: OnceLock<Vec<(String, String, u32)>>,
    /// The logic that runs now, its file and function.
    logic: Mutex<Option<(String, String)>>,
}

impl Run {
    pub fn new(limit: Duration) -> Self {
        Run {
            clock: Arc::new(Clock::new(limit)),
            phase: Mutex::new(Phase::Working),
            limit,
            passed: OnceLock::new(),
            questions: OnceLock::new(),
            logic: Mutex::new(None),
        }
    }

    /// Has what runs from here on end after `time`, or with the request if that is sooner.
    pub fn end_within(&self, time: Duration) {
        self.clock.set_query_end(Some(Instant::now() + time));
    }

    /// What runs from here on may take half of the time of the request (FA-R69).
    pub fn end_at_half_time(&self) {
        self.end_within(self.limit / 2);
    }

    /// Lifts a nearer end.
    pub fn end_with_the_request(&self) {
        self.clock.set_query_end(None);
    }

    /// Notes the change files of a trial once they and their checks have passed: from here on an
    /// answer says so, also that of the watchdog (FA-R70).
    pub fn passed(&self, files: &[String]) {
        // There is one trial per request, so they are noted once.
        let _ = self.passed.set(files.to_vec());
    }

    fn lock(&self) -> MutexGuard<'_, Phase> {
        self.phase.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The questions of the app, noted before anything runs.
    pub fn note_questions(&self, questions: &[Question], readings: &[Reading]) {
        let named = questions
            .iter()
            .map(|q| (q.name.clone(), q.file.clone(), q.sql.line))
            .chain(
                readings
                    .iter()
                    .map(|r| (r.name.clone(), r.file.clone(), r.line)),
            );
        // There is one app per request, so they are noted once.
        let _ = self.questions.set(named.collect());
    }

    /// The only place that commits a press; `message` is what the press says once it is saved.
    pub fn commit(&self, conn: &mut Connection, message: String) -> rusqlite::Result<()> {
        self.commit_saved(conn, Saved::Press(message))
    }

    /// Commits the changes of `files` to the app's data.
    pub fn commit_changes(
        &self,
        conn: &mut Connection,
        files: Vec<String>,
    ) -> rusqlite::Result<()> {
        self.commit_saved(conn, Saved::Changes(files))
    }

    fn commit_saved(&self, conn: &mut Connection, what: Saved) -> rusqlite::Result<()> {
        let mut phase = self.lock();
        self.commit_under(&phase, conn)?;
        *phase = Phase::Saved {
            what,
            question: None,
        };
        Ok(())
    }

    /// Commits the tables that a prepare or a press has made, or the changes of a trial on its
    /// copy. The watchdog waits for it too, but the answer says nothing as saved by it.
    pub fn commit_tables(&self, conn: &mut Connection) -> rusqlite::Result<()> {
        let phase = self.lock();
        self.commit_under(&phase, conn)
    }

    fn commit_under(&self, phase: &Phase, conn: &mut Connection) -> rusqlite::Result<()> {
        // The answer is given: it says that nothing more is saved.
        if *phase == Phase::Answered {
            let late = ffi::Error::new(ffi::SQLITE_INTERRUPT);
            return Err(rusqlite::Error::SqliteFailure(late, None));
        }
        open::commit(conn, &self.clock)
    }

    /// Notes the question that runs now, when something is saved.
    pub fn running(&self, name: &str) {
        if let Phase::Saved { question, .. } = &mut *self.lock() {
            *question = Some(name.to_string());
        }
    }

    /// Notes the logic that runs now, its file and function, so that the watchdog can name it.
    pub(crate) fn running_logic(&self, logic: Option<(&str, &str)>) {
        let logic = logic.map(|(file, function)| (file.to_string(), function.to_string()));
        *self.logic.lock().unwrap_or_else(PoisonError::into_inner) = logic;
    }

    /// The answer of a request whose time is over before anything is saved.
    fn late(&self) -> CoreAnswer {
        let logic = self.logic.lock().unwrap_or_else(PoisonError::into_inner);
        match &*logic {
            Some((file, function)) => {
                answers::failed(code::TOO_SLOW, logic::late_words(file, function))
            }
            None => answers::too_slow(),
        }
    }

    /// Keeps `answer`, which is finished, while more is worked out that it can do without
    /// (FA-R261): from here on the watchdog gives it. Nothing more is committed after this.
    pub(crate) fn keep(&self, answer: &CoreAnswer) {
        let mut phase = self.lock();
        if *phase != Phase::Answered {
            *phase = Phase::Finished(Box::new(answer.clone()));
        }
    }

    /// Takes the one answer of the request: gives the phase to the first that asks, and `None`
    /// after that.
    pub fn claim(&self) -> Option<Phase> {
        let phase = std::mem::replace(&mut *self.lock(), Phase::Answered);
        (phase != Phase::Answered).then_some(phase)
    }

    /// For the watchdog, when the time is over: gives `end` the answer, unless there is one
    /// already. It holds the lock while `end` runs, which is to end the program, so nothing is
    /// committed after the answer was chosen. A commit that runs is waited for.
    pub fn time_is_over(&self, end: impl FnOnce(&CoreAnswer)) {
        let mut phase = self.lock();
        let answer = match &*phase {
            Phase::Working => {
                let passed = self.passed.get().cloned().unwrap_or_default();
                answers::with_changes(self.late(), passed)
            }
            Phase::Saved { what, question } => {
                let question = question.as_deref();
                self.saved(what, question, answers::LATE, answers::LATE_FIX)
            }
            Phase::Finished(answer) => {
                eprintln!("{}", place::NO_PICTURE);
                (**answer).clone()
            }
            Phase::Answered => return,
        };
        *phase = Phase::Answered;
        end(&answer);
    }

    /// The answer of what is saved and whose data can't be given (FA-R15, FA-R67). The fault
    /// names `question`, or the first one when none has started.
    pub fn saved(
        &self,
        what: &Saved,
        question: Option<&str>,
        wrong: &str,
        fix: &str,
    ) -> CoreAnswer {
        let questions = self.questions.get().map(Vec::as_slice).unwrap_or_default();
        let named = questions
            .iter()
            .find(|(name, ..)| question.is_none_or(|wanted| wanted == name));
        let fault =
            named.map(|(name, file, line)| answers::fault_of(file, name, *line, wrong, fix));
        match what {
            Saved::Press(message) => answers::saved_without_data(message.clone(), fault),
            Saved::Changes(files) => answers::changed_without_data(files.clone(), fault),
        }
    }
}

#[cfg(test)]
mod tests {
    use vam_spec::app_files::sql::Sql;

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
                what: Saved::Press("done".into()),
                question: None
            }
        );
    }

    fn begun(sql: &str) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(&format!("CREATE TABLE t (v); BEGIN; {sql}"))
            .unwrap();
        conn
    }

    /// What the watchdog would print now.
    fn over(run: &Run) -> Option<CoreAnswer> {
        let mut printed = None;
        run.time_is_over(|answer| printed = Some(answer.clone()));
        printed
    }

    fn noted() -> Run {
        let run = Run::new(Duration::from_secs(1));
        let question = |name: &str, line| Question {
            name: name.into(),
            many: true,
            page: None,
            file: "queries.sql".into(),
            sql: Sql {
                text: "select 1".into(),
                line,
            },
        };
        run.note_questions(&[question("first", 2), question("second", 4)], &[]);
        run
    }

    #[test]
    fn the_commit_holds_the_lock_until_the_press_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.db");
        let mut conn = Connection::open(&file).unwrap();
        conn.busy_timeout(Duration::from_secs(5)).unwrap();
        conn.execute_batch("CREATE TABLE t (v); BEGIN; INSERT INTO t VALUES (1);")
            .unwrap();
        // It keeps the commit waiting.
        let reader = Connection::open(&file).unwrap();
        reader
            .execute_batch("BEGIN; SELECT count(*) FROM t;")
            .unwrap();
        let run = noted();
        std::thread::scope(|scope| {
            let commit = scope.spawn(|| run.commit(&mut conn, "done".into()));
            std::thread::sleep(Duration::from_millis(100));
            assert!(run.phase.try_lock().is_err());
            let watchdog = scope.spawn(|| over(&run));
            std::thread::sleep(Duration::from_millis(100));
            assert!(!watchdog.is_finished());
            reader.execute_batch("ROLLBACK").unwrap();
            commit.join().unwrap().unwrap();
            let answer = watchdog.join().unwrap().unwrap();
            assert!(answer.ok && answer.state.is_none(), "{answer:?}");
            assert_eq!(answer.result.unwrap().message, "done");
        });
    }

    #[test]
    fn the_watchdog_says_what_is_saved_and_takes_the_one_answer() {
        // Nothing is saved, and from here on nothing can be.
        let run = noted();
        let answer = over(&run).unwrap();
        assert_eq!(answer.error.unwrap().code, "too_slow");
        assert_eq!(run.claim(), None);
        assert!(run.commit(&mut begun(""), String::new()).is_err());
        assert!(run.commit_tables(&mut begun("")).is_err());

        // Saved: the fault names the question that runs, or the first one before any did.
        for (running, named) in [
            (None, "line 2, question first"),
            (Some("second"), "line 4, question second"),
        ] {
            let run = noted();
            run.commit(&mut begun(""), "done".into()).unwrap();
            if let Some(name) = running {
                run.running(name);
            }
            let answer = over(&run).unwrap();
            assert!(answer.ok && answer.error.is_none(), "{answer:?}");
            let fault = answer.core.unwrap().faults[0].to_string();
            assert!(fault.contains(named), "{fault}");
        }

        // An answer that is given is the only one.
        let run = noted();
        assert_eq!(run.claim(), Some(Phase::Working));
        assert_eq!(over(&run), None);
    }

    #[test]
    fn saved_changes_are_told_as_saved_when_the_time_is_over() {
        let files = vec!["changes/001-a.sql".to_string()];
        let run = noted();
        run.commit_changes(&mut begun(""), files.clone()).unwrap();
        run.running("second");
        let answer = over(&run).unwrap();
        assert!(answer.ok && answer.error.is_none(), "{answer:?}");
        assert!(answer.state.is_none() && answer.result.is_none());
        let core = answer.core.unwrap();
        assert_eq!(core.changes, files);
        let fault = core.faults[0].to_string();
        assert!(fault.contains("line 4, question second"), "{fault}");

        // After the answer is given, nothing more is committed.
        let run = noted();
        over(&run).unwrap();
        let mut conn = begun("INSERT INTO t VALUES (1);");
        assert!(run.commit_changes(&mut conn, files).is_err());
        assert!(!conn.is_autocommit());
    }

    #[test]
    fn the_commit_of_the_tables_saves_no_press() {
        let run = noted();
        run.commit_tables(&mut begun("")).unwrap();
        assert_eq!(phase(&run), Phase::Working);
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
