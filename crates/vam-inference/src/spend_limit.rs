//! Token ceilings, enforced by the session's broker before a model call (harness hardening HH7).
//!
//! The host tells the broker which run the session serves and that run's ceilings
//! (`loop.maxRunTokens`, `loop.maxStepTokens`), and reads the run's total from `run_models`
//! (embedding rows left out, HH-R74). Before each call the broker refuses a run at or over its
//! ceiling (HH-R73), and a job step call whose step is at or over its own (HH-R77). A call already
//! being served finishes, so a run goes over by at most one call.
//!
//! The broker keeps its own count per run for the session's life: the last total it read plus the
//! tokens it served since. When the total cannot be read it checks that count, and it serves
//! unchecked only while it has none (HH-R75). Job step counts live only here, per run and step,
//! from the step's served job-lane calls; a new session starts them again (HH-R77).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub use vam_spec::spend_limit::{
    run_ceiling_message, step_ceiling_message, JOB_STEP_TOKEN_CEILING, RUN_TOKEN_CEILING,
};

/// The run a session serves now and its ceilings; 0 = no ceiling of that kind (HH-R72).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpendCeilings {
    pub run_id: String,
    pub run: u64,
    pub step: u64,
}

/// Which ceiling refused a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CeilingKind {
    Run,
    Step,
}

/// A call refused at a ceiling: what it had used and the ceiling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CeilingRefusal {
    pub kind: CeilingKind,
    pub run_id: String,
    pub used: u64,
    pub ceiling: u64,
}

impl CeilingRefusal {
    /// The refusal's message, with its shared prefix.
    pub fn message(&self) -> String {
        match self.kind {
            CeilingKind::Run => run_ceiling_message(self.used, self.ceiling),
            CeilingKind::Step => step_ceiling_message(self.used, self.ceiling),
        }
    }
}

/// What vamd provides. Each method is called per request.
pub trait SpendLimitHost: Send + Sync {
    /// The run bound to the session and its ceilings: `Ok(None)` when no run is bound, `Err` when
    /// it cannot be read (the broker then uses the last ceilings it read).
    fn ceilings(&self) -> Result<Option<SpendCeilings>, String>;
    /// The run's tokens so far: prompt plus completion of its `run_models` rows, embedding rows
    /// left out.
    fn run_total(&self, run_id: &str) -> Result<u64, String>;
    /// Told of every refusal; records the first of each kind (HH-R78, HH-R80) and returns the
    /// error details to send (the `QUOTA` typed denial).
    fn refused(&self, refusal: &CeilingRefusal) -> Vec<prost_types::Any>;
}

#[derive(Debug, Default)]
struct RunCount {
    /// The last total read plus what was served since; `None` until the first read or call.
    kept: Option<u64>,
    /// Tokens of each job step's served calls, by step id.
    steps: HashMap<String, u64>,
}

#[derive(Debug, Default)]
struct State {
    last: Option<SpendCeilings>,
    runs: HashMap<String, RunCount>,
}

/// The session broker's ceiling check.
#[derive(Clone)]
pub struct SpendLimit {
    host: Arc<dyn SpendLimitHost>,
    state: Arc<Mutex<State>>,
}

impl std::fmt::Debug for SpendLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpendLimit").finish_non_exhaustive()
    }
}

impl SpendLimit {
    pub fn new(host: Arc<dyn SpendLimitHost>) -> Self {
        Self {
            host,
            state: Arc::new(Mutex::new(State::default())),
        }
    }

    /// The host this check reports to.
    pub fn host(&self) -> &Arc<dyn SpendLimitHost> {
        &self.host
    }

    /// The run and ceilings for this request: read from the host, else the last read.
    pub fn ceilings(&self) -> Option<SpendCeilings> {
        match self.host.ceilings() {
            Ok(found) => {
                if let Ok(mut state) = self.state.lock() {
                    state.last = found.clone();
                }
                found
            }
            Err(error) => {
                eprintln!("[inference-broker] run ceilings not read, using the last read: {error}");
                self.state.lock().ok().and_then(|s| s.last.clone())
            }
        }
    }

    /// HH-R73, HH-R75: `Some` when the run is at or over its ceiling before this call.
    pub fn check_run(&self, c: &SpendCeilings) -> Option<CeilingRefusal> {
        if c.run == 0 {
            return None;
        }
        let read = self.host.run_total(&c.run_id);
        let mut state = self.state.lock().ok()?;
        let count = state.runs.entry(c.run_id.clone()).or_default();
        let used = match read {
            Ok(total) => {
                // The host's rows can trail the call just served: never count below our own.
                let used = count.kept.map_or(total, |kept| kept.max(total));
                count.kept = Some(used);
                used
            }
            Err(error) => {
                eprintln!(
                    "[inference-broker] warning: run total not read, checking the broker's own count: {error}"
                );
                // No count yet: serve unchecked, once (the call's usage starts one).
                count.kept?
            }
        };
        (used >= c.run).then(|| CeilingRefusal {
            kind: CeilingKind::Run,
            run_id: c.run_id.clone(),
            used,
            ceiling: c.run,
        })
    }

    /// HH-R77: `Some` when the job step is at or over its ceiling before this call.
    pub fn check_step(&self, c: &SpendCeilings, step: &str) -> Option<CeilingRefusal> {
        if c.step == 0 {
            return None;
        }
        let state = self.state.lock().ok()?;
        let used = state
            .runs
            .get(&c.run_id)
            .and_then(|r| r.steps.get(step))
            .copied()
            .unwrap_or(0);
        (used >= c.step).then(|| CeilingRefusal {
            kind: CeilingKind::Step,
            run_id: c.run_id.clone(),
            used,
            ceiling: c.step,
        })
    }

    /// A served call's tokens: added to the run's kept count and, for a job step, to the step.
    pub fn served(&self, run_id: &str, step: Option<&str>, tokens: u64) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let count = state.runs.entry(run_id.to_string()).or_default();
        count.kept = Some(count.kept.unwrap_or(0).saturating_add(tokens));
        if let Some(step) = step {
            let slot = count.steps.entry(step.to_string()).or_default();
            *slot = slot.saturating_add(tokens);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    #[derive(Default)]
    struct Host {
        total: AtomicU64,
        failing: AtomicBool,
    }

    impl SpendLimitHost for Host {
        fn ceilings(&self) -> Result<Option<SpendCeilings>, String> {
            Ok(None)
        }
        fn run_total(&self, _run_id: &str) -> Result<u64, String> {
            if self.failing.load(Ordering::SeqCst) {
                Err("database is locked".into())
            } else {
                Ok(self.total.load(Ordering::SeqCst))
            }
        }
        fn refused(&self, _refusal: &CeilingRefusal) -> Vec<prost_types::Any> {
            vec![]
        }
    }

    fn ceil(run: u64, step: u64) -> SpendCeilings {
        SpendCeilings {
            run_id: "r".into(),
            run,
            step,
        }
    }

    #[test]
    fn a_run_at_its_ceiling_is_refused_and_one_below_is_served() {
        let host = Arc::new(Host::default());
        let limit = SpendLimit::new(host.clone());
        host.total.store(999, Ordering::SeqCst);
        assert_eq!(limit.check_run(&ceil(1000, 0)), None);
        host.total.store(1000, Ordering::SeqCst);
        let refusal = limit.check_run(&ceil(1000, 0)).unwrap();
        assert_eq!(
            (refusal.kind, refusal.used, refusal.ceiling),
            (CeilingKind::Run, 1000, 1000)
        );
        assert_eq!(
            refusal.message(),
            "run_token_ceiling: run token ceiling reached (1000 of 1000 tokens)"
        );
    }

    #[test]
    fn zero_never_refuses() {
        let host = Arc::new(Host::default());
        host.total.store(u64::MAX, Ordering::SeqCst);
        let limit = SpendLimit::new(host);
        limit.served("r", Some("1"), u64::MAX);
        assert_eq!(limit.check_run(&ceil(0, 0)), None);
        assert_eq!(limit.check_step(&ceil(0, 0), "1"), None);
    }

    #[test]
    fn a_failed_total_read_serves_once_then_checks_the_kept_count() {
        let host = Arc::new(Host::default());
        host.failing.store(true, Ordering::SeqCst);
        let limit = SpendLimit::new(host.clone());
        // No count yet: served unchecked.
        assert_eq!(limit.check_run(&ceil(1000, 0)), None);
        limit.served("r", None, 1200);
        // Still unreadable: the kept count refuses.
        let refusal = limit.check_run(&ceil(1000, 0)).unwrap();
        assert_eq!(refusal.used, 1200);
        // The kept count also never reads below what was served when the host's rows trail.
        host.failing.store(false, Ordering::SeqCst);
        host.total.store(10, Ordering::SeqCst);
        assert_eq!(limit.check_run(&ceil(1000, 0)).unwrap().used, 1200);
    }

    #[test]
    fn a_step_counts_only_its_own_served_job_calls() {
        let host = Arc::new(Host::default());
        let limit = SpendLimit::new(host);
        let c = ceil(0, 20_000);
        limit.served("r", None, 50_000);
        assert_eq!(limit.check_step(&c, "1"), None);
        limit.served("r", Some("1"), 19_999);
        assert_eq!(limit.check_step(&c, "1"), None);
        limit.served("r", Some("1"), 1);
        let refusal = limit.check_step(&c, "1").unwrap();
        assert_eq!((refusal.kind, refusal.used), (CeilingKind::Step, 20_000));
        assert!(refusal.message().starts_with(JOB_STEP_TOKEN_CEILING));
        assert_eq!(limit.check_step(&c, "2"), None);
        // Another run of the same session starts from nothing.
        let other = SpendCeilings {
            run_id: "r2".into(),
            ..c
        };
        assert_eq!(limit.check_step(&other, "1"), None);
    }
}
