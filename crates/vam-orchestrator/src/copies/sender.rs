//! When rounds run (DS-R615, R638), and the watch beside them.

use std::time::Duration;

use tokio::time::Instant;

use super::round::{Ended, Sender};
use super::{notice, watching};

const EVERY: Duration = Duration::from_secs(300);
/// How long after a start of vamd the first round begins.
const FIRST: Duration = Duration::from_secs(15);
/// How often waiting time is counted.
const COUNT_EVERY: Duration = Duration::from_secs(60);

/// The wait after `failed` rounds that failed one after the other: 5, 10, 20, 40, then 60 minutes.
pub(super) fn wait_after(failed: u32, every: Duration) -> Duration {
    let longer = 1u32 << failed.saturating_sub(1).min(4);
    (every * longer).min(every * 12)
}

/// Removes what a kill left in the work folder. Everything there is locked.
fn empty_work_dir(sender: &Sender) {
    let dir = sender.work_dir();
    let emptied = match std::fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => super::sending::make_work_dir(&dir),
    };
    if let Err(e) = emptied {
        tracing::error!(kind = ?e.kind(), "the work folder of the copies can't be emptied");
    }
}

/// Runs until vamd stops. `every` is only set by a test node.
pub async fn run(sender: Sender, every: Option<Duration>) {
    // An empty stand-in database says nothing about the copies (DS-R642).
    if sender.store.is_degraded() {
        return;
    }
    empty_work_dir(&sender);
    let every = every.unwrap_or(EVERY);
    tokio::join!(watch(&sender, every), rounds(&sender, every));
}

async fn watch(sender: &Sender, every: Duration) {
    let mut counted = Instant::now();
    let mut noted: Option<Instant> = None;
    loop {
        if noted.is_none_or(|at| at.elapsed() >= every) {
            noted = Some(Instant::now());
            let (store, layout) = (sender.store.clone(), sender.layout.clone());
            let done = tokio::task::spawn_blocking(move || watching::note_seen(&store, &layout));
            if let Ok(Err(e)) = done.await {
                tracing::error!("the newest versions of the apps aren't noted: {e}");
            }
        }
        tokio::time::sleep(COUNT_EVERY.min(every)).await;
        let elapsed = counted.elapsed();
        counted = Instant::now();
        let elapsed = i64::try_from(elapsed.as_millis()).unwrap_or(0);
        notice::look(&sender.store, elapsed);
    }
}

async fn rounds(sender: &Sender, every: Duration) {
    let mut wait = FIRST.min(every);
    let mut failed = 0;
    loop {
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            // A change of the settings.
            () = sender.store.copies_line.wake.notified() => failed = 0,
        }
        match one_round(sender).await {
            Some(Ended::Done | Ended::Idle | Ended::TakenOver) => failed = 0,
            Some(Ended::Changed) => {
                wait = Duration::ZERO;
                continue;
            }
            Some(Ended::Failed(_) | Ended::Broken) | None => failed += 1,
        }
        wait = wait_after(failed, every);
    }
}

/// On a thread of its own: vamd doesn't wait for a big upload when it stops.
async fn one_round(sender: &Sender) -> Option<Ended> {
    let (tell, told) = tokio::sync::oneshot::channel();
    let (sender, rt) = (sender.clone(), tokio::runtime::Handle::current());
    let thread = std::thread::Builder::new().name("copies".into());
    let started = thread.spawn(move || {
        let _ = tell.send(sender.round(&rt));
    });
    if started.is_err() {
        tracing::error!("no thread for a round of the copies");
        return None;
    }
    // A round that panicked answers nothing, and counts as failed.
    told.await.ok()
}

#[cfg(test)]
mod tests;
