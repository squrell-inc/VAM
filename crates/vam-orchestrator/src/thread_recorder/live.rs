//! The recorder's part in live answer text: which exchange is live, its text as the model
//! writes it, and its end.
//!
//! An exchange is live only when [`ThreadRecorder`] recorded its request as the main
//! conversation of a run a person started. That is decided before the provider is called, so
//! no text arrives before it. Nothing here can fail or hold the model call: the secrets are
//! read beside it, and only its end waits, at most [`LIVE_WAIT`].

use std::sync::Arc;
use std::time::Duration;

use super::ThreadRecorder;
use crate::live_reply::{live_patterns, LiveReply};

/// The longest the end of a model answer waits for its live text to be masked. A reply that
/// takes longer is not shown.
pub(super) const LIVE_WAIT: Duration = Duration::from_secs(2);

/// One live exchange.
pub(super) struct Exchange {
    pub(super) reply: Arc<LiveReply>,
    /// Reads the secrets to mask with; false when it could not.
    pub(super) masking: tokio::task::JoinHandle<bool>,
}

impl Exchange {
    /// The end of a recorded answer: the live text gets all that is left, before the guest
    /// can act on the answer. `calls_read_from_text` is what the log took from the text.
    pub(super) async fn finish(self, calls_read_from_text: bool) {
        let Exchange { reply, masking } = self;
        let whole = async {
            if !masking.await.unwrap_or(false) {
                return false;
            }
            let reply = reply.clone();
            tokio::task::spawn_blocking(move || reply.finish(calls_read_from_text))
                .await
                .is_ok()
        };
        if !matches!(tokio::time::timeout(LIVE_WAIT, whole).await, Ok(true)) {
            reply.drop_text();
        }
    }
}

impl ThreadRecorder {
    /// Starts the live text of an exchange whose request was just recorded as main, when the
    /// session's run is one to show.
    pub(super) fn go_live(&self, exchange_id: u64, sent_tools: Vec<String>) {
        let Some(store) = self.commits.clone() else {
            return;
        };
        store.sweep_live_runs();
        let Some(run) = store.live_run_of_session(&self.session_id) else {
            return;
        };
        let Some(reply) = store.start_live_reply(&run.run_id, &run.owner, sent_tools) else {
            return;
        };
        let masked = reply.clone();
        let masking = tokio::spawn(async move {
            match live_patterns(store.clone(), run.owner).await {
                Ok(patterns) => {
                    masked.mask_with(patterns);
                    true
                }
                Err(e) => {
                    tracing::warn!(run_id = %run.run_id, "no live text for this run: {e}");
                    store.live.turn_off(&run.run_id);
                    false
                }
            }
        });
        if let Ok(mut live) = self.live.lock() {
            live.insert(exchange_id, Exchange { reply, masking });
        }
    }

    /// The model's next text: one lookup and one append.
    pub(super) fn live_text(&self, exchange_id: u64, text: &str) {
        if let Ok(live) = self.live.lock() {
            if let Some(exchange) = live.get(&exchange_id) {
                exchange.reply.push(text);
            }
        }
    }

    pub(super) fn take_live(&self, exchange_id: u64) -> Option<Exchange> {
        self.live.lock().ok()?.remove(&exchange_id)
    }
}

#[cfg(test)]
mod tests;
