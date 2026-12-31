//! Cold-start phase timing harness, gated on `VAM_TIMING=1`.
//!
//! When disabled (default), `mark` and `finish` are no-ops with no allocations
//! beyond the struct itself on the stack.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub struct PhaseTimer {
    enabled: bool,
    run_id: String,
    session_id: String,
    workspace_id: String,
    kernel_path: Option<String>,
    start: Instant,
    last: Instant,
    steps: Vec<(&'static str, u128)>,
    finished: bool,
}

impl PhaseTimer {
    pub fn start(run_id: String, session_id: String, workspace_id: String) -> Self {
        let enabled = std::env::var("VAM_TIMING").ok().as_deref() == Some("1");
        let now = Instant::now();
        Self {
            enabled,
            run_id,
            session_id,
            workspace_id,
            kernel_path: None,
            start: now,
            last: now,
            steps: Vec::new(),
            finished: false,
        }
    }

    pub fn shared(run_id: String, session_id: String, workspace_id: String) -> SharedPhaseTimer {
        Arc::new(Mutex::new(Self::start(run_id, session_id, workspace_id)))
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn step_labels(&self) -> Vec<&'static str> {
        self.steps.iter().map(|(label, _)| *label).collect()
    }

    pub fn set_kernel_path(&mut self, path: impl AsRef<Path>) {
        if self.enabled {
            self.kernel_path = Some(path.as_ref().display().to_string());
        }
    }

    pub fn mark(&mut self, label: &'static str) {
        if !self.enabled {
            return;
        }
        let now = Instant::now();
        let micros = now.duration_since(self.last).as_micros();
        self.steps.push((label, micros));
        self.last = now;

        tracing::info!(
            target: "vam.timing",
            run_id = %self.run_id,
            session_id = %self.session_id,
            step = label,
            duration_us = micros as u64,
            "Phase step completed: {} in {} us",
            label,
            micros
        );
    }

    pub fn merge_steps(&mut self, sub: Vec<(&'static str, u128)>) {
        if !self.enabled || sub.is_empty() {
            return;
        }
        for (label, micros) in &sub {
            tracing::info!(
                target: "vam.timing",
                run_id = %self.run_id,
                session_id = %self.session_id,
                step = *label,
                duration_us = *micros as u64,
                "Merged sub-step: {} in {} us",
                label,
                micros
            );
        }
        self.steps.extend(sub);
    }

    pub fn finish(&mut self) {
        if !self.enabled || self.finished {
            return;
        }
        self.finished = true;
        let total_us = self.start.elapsed().as_micros() as u64;

        tracing::info!(
            target: "vam.timing",
            run_id = %self.run_id,
            session_id = %self.session_id,
            workspace_id = %self.workspace_id,
            total_us = total_us,
            step_count = self.steps.len(),
            "Phase timing completed in {} us across {} steps",
            total_us,
            self.steps.len()
        );

        // Optional legacy stderr JSON fallback if explicitly requested
        if std::env::var("VAM_TIMING_STDERR_JSON").ok().as_deref() == Some("1") {
            let mut steps_obj = serde_json::Map::new();
            for (label, micros) in &self.steps {
                steps_obj.insert(
                    (*label).to_string(),
                    serde_json::Value::Number(serde_json::Number::from(*micros as u64)),
                );
            }
            let line = serde_json::json!({
                "type": "vam.phase_timing",
                "run_id": self.run_id,
                "session_id": self.session_id,
                "workspace_id": self.workspace_id,
                "kernel_path": self.kernel_path.as_deref().unwrap_or(""),
                "total_us": total_us,
                "steps": steps_obj,
            });
            eprintln!("{}", line);
        }
    }
}

impl Drop for PhaseTimer {
    fn drop(&mut self) {
        self.finish();
    }
}

pub type SharedPhaseTimer = Arc<Mutex<PhaseTimer>>;

pub fn mark_shared(timer: &Option<SharedPhaseTimer>, label: &'static str) {
    if let Some(t) = timer {
        if let Ok(mut guard) = t.lock() {
            guard.mark(label);
        }
    }
}

pub fn merge_shared(timer: &Option<SharedPhaseTimer>, sub: Vec<(&'static str, u128)>) {
    if let Some(t) = timer {
        if let Ok(mut guard) = t.lock() {
            guard.merge_steps(sub);
        }
    }
}

pub fn set_kernel_shared(timer: &Option<SharedPhaseTimer>, path: impl AsRef<Path>) {
    if let Some(t) = timer {
        if let Ok(mut guard) = t.lock() {
            guard.set_kernel_path(path);
        }
    }
}

pub fn finish_shared(timer: &Option<SharedPhaseTimer>) {
    if let Some(t) = timer {
        if let Ok(mut guard) = t.lock() {
            guard.finish();
        }
    }
}

/// Where the time of one open or press of an app went (full-apps FA-R421). `Line` is the wait for
/// the Space's turn, `Machine` the start or wake of the machine (with the first greeting of its
/// core), `Core` what the machine took to answer, `Drawing` the page. What is left of the total is
/// VAM's own checking and saving.
#[derive(Debug, Clone, Copy)]
pub enum AppPart {
    Line,
    Machine,
    Core,
    Drawing,
}

/// The times of one open or press. Numbers and ids only: nothing of an app is kept.
#[derive(Debug)]
pub struct AppTimer {
    kind: &'static str,
    page: String,
    start: Instant,
    parts: [AtomicU64; 4],
    cold: AtomicBool,
}

tokio::task_local! {
    static APP_TIMER: Arc<AppTimer>;
}

impl AppTimer {
    /// `None` without `VAM_TIMING=1`: nothing is then measured or written.
    pub fn start(kind: &'static str, page: &str) -> Option<Arc<AppTimer>> {
        (std::env::var("VAM_TIMING").ok().as_deref() == Some("1")).then(|| {
            Arc::new(AppTimer {
                kind,
                page: page.to_string(),
                start: Instant::now(),
                parts: Default::default(),
                cold: AtomicBool::new(false),
            })
        })
    }

    fn line(&self, status: u16) -> String {
        let total = self.start.elapsed().as_micros() as u64;
        let [line, machine, core, drawing] =
            std::array::from_fn(|n| self.parts[n].load(Ordering::Relaxed));
        let checking = total.saturating_sub(line + machine + core + drawing);
        format!(
            "app timing: kind={} page={} status={status} cold={} line_us={line} \
             machine_us={machine} core_us={core} drawing_us={drawing} checking_us={checking} \
             total_us={total}",
            self.kind,
            self.page,
            self.cold.load(Ordering::Relaxed),
        )
    }
}

/// Runs `work` with `timer` as the one that [`app_part`] adds to.
pub async fn app_timed<F: std::future::Future>(timer: Option<Arc<AppTimer>>, work: F) -> F::Output {
    match timer {
        Some(timer) => APP_TIMER.scope(timer, work).await,
        None => work.await,
    }
}

/// Adds the time since `since` to `part` of the open or press that is being timed.
pub fn app_part(part: AppPart, since: Instant) {
    let _ = APP_TIMER.try_with(|timer| {
        let us = since.elapsed().as_micros() as u64;
        timer.parts[part as usize].fetch_add(us, Ordering::Relaxed);
    });
}

/// The open or press that is being timed started a machine.
pub fn app_cold() {
    let _ = APP_TIMER.try_with(|timer| timer.cold.store(true, Ordering::Relaxed));
}

/// Writes the one line of `timer`, with the status that the route answers.
pub fn app_finish(timer: &Option<Arc<AppTimer>>, status: u16) {
    if let Some(timer) = timer {
        tracing::info!(target: "vam.timing", "{}", timer.line(status));
    }
}

#[cfg(test)]
mod app_timer_tests {
    use super::*;

    fn timer() -> Arc<AppTimer> {
        Arc::new(AppTimer {
            kind: "press",
            page: "pg_1".to_string(),
            start: Instant::now() - std::time::Duration::from_millis(50),
            parts: Default::default(),
            cold: AtomicBool::new(false),
        })
    }

    #[tokio::test]
    async fn parts_add_up_and_what_is_left_is_checking() {
        let t = timer();
        app_timed(Some(t.clone()), async {
            let ago = Instant::now() - std::time::Duration::from_millis(10);
            app_part(AppPart::Core, ago);
            app_part(AppPart::Core, ago);
            app_cold();
        })
        .await;
        // Outside of a timed open or press nothing is added.
        app_part(
            AppPart::Line,
            Instant::now() - std::time::Duration::from_secs(9),
        );
        let line = t.line(200);
        assert!(line.starts_with("app timing: kind=press page=pg_1 status=200 cold=true"));
        let get = |key: &str| -> u64 {
            let rest = line.split(&format!(" {key}=")).nth(1).expect(key);
            rest.split(' ').next().unwrap().parse().expect(key)
        };
        assert_eq!(get("line_us"), 0);
        assert!(get("core_us") >= 20_000);
        assert!(get("total_us") >= get("core_us") + get("checking_us"));
    }
}
