//! Live answer text on one open stream (`reply.delta`).
//!
//! Order (LS-R15): a look reads the outbox first and live memory after it. The recorder
//! finishes a reply before the guest gets the end of the model's answer, so before any event
//! the reply causes can be stored: an event that was read implies its reply is marked
//! complete, and complete replies are queued before the events. The reply still being written
//! is queued after them, only once the outbox is caught up, and only when it was there before
//! the outbox was read: then every step of the replies before it was in that read.
//!
//! Before each piece goes out, its reply must still be live and its run still the caller's,
//! started by a person and not ended.

use std::collections::HashMap;
use std::sync::Arc;

use super::{Feed, Frame, LiveText, Queued};
use crate::live_reply::{LiveReply, ReplyState, RunReplies, Sent};
use crate::workflow::SqliteWorkflowStore;

/// Where one connection is in one run's live text.
#[derive(Debug, Default)]
pub(super) struct Reading {
    /// No reply with a smaller number is sent.
    floor: u64,
    /// The newest reply this connection took text from, and how far.
    reply: u64,
    sent: Sent,
}

/// The newest reply number of each run before a look.
pub(super) type Writing = HashMap<String, u64>;

/// The position of a new or reset connection: each run from its newest reply on, so no
/// earlier one (LS-R16).
pub(super) fn at_open(store: &SqliteWorkflowStore, user: &str) -> HashMap<String, Reading> {
    store
        .live
        .of_owner(user)
        .into_iter()
        .map(|run| {
            let reading = Reading {
                floor: run.newest,
                ..Default::default()
            };
            (run.run_id, reading)
        })
        .collect()
}

impl Feed {
    /// Masks what the caller's replies got since the last look, off the async threads, and
    /// says which replies there were before the outbox is read.
    pub(super) async fn mask_new_text(&mut self) -> Writing {
        let runs = self.store.live.of_owner(&self.user);
        let waiting: Vec<Arc<LiveReply>> = runs
            .iter()
            .filter_map(|run| run.current.clone())
            .filter(|reply| reply.has_new_text())
            .collect();
        if !waiting.is_empty() {
            let replies = waiting.clone();
            let masked =
                tokio::task::spawn_blocking(move || replies.iter().for_each(|r| r.advance()));
            if masked.await.is_err() {
                // Half-masked text is never shown.
                waiting.iter().for_each(|r| r.drop_text());
            }
        }
        runs.into_iter()
            .map(|run| (run.run_id, run.newest))
            .collect()
    }

    /// The new pieces of the caller's replies: those of complete replies (of one run, the
    /// previous before the current one), and those of replies still being written, which
    /// are taken only when `caught_up` with the outbox.
    pub(super) fn live_pieces(
        &mut self,
        writing: &Writing,
        caught_up: bool,
    ) -> (Vec<Queued>, Vec<Queued>) {
        let runs = self.store.live.of_owner(&self.user);
        self.live
            .retain(|run_id, _| runs.iter().any(|run| run.run_id == *run_id));
        let (mut finished, mut open) = (Vec::new(), Vec::new());
        for RunReplies {
            run_id,
            previous,
            current,
            ..
        } in runs
        {
            let reading = self.live.entry(run_id.clone()).or_default();
            let existed = writing.get(&run_id).copied().unwrap_or(0);
            for reply in [previous, current].into_iter().flatten() {
                let number = reply.number();
                if number < reading.floor || number < reading.reply {
                    continue;
                }
                let mut sent = if number == reading.reply {
                    reading.sent
                } else {
                    Sent::default()
                };
                let (pieces, state) = reply.pieces(&mut sent);
                let into = match state {
                    ReplyState::Done => &mut finished,
                    ReplyState::Open if caught_up && number <= existed => &mut open,
                    ReplyState::Open | ReplyState::Dropped => continue,
                };
                reading.reply = number;
                reading.sent = sent;
                into.extend(pieces.into_iter().map(|piece| Queued {
                    frame: Frame::Reply {
                        run_id: run_id.clone(),
                        reply: number,
                        at: piece.at,
                        text: LiveText(piece.text),
                    },
                    reply: Some(reply.clone()),
                }));
            }
        }
        (finished, open)
    }

    /// Whether a queued piece may still go out. A refused piece ends its reply on this
    /// connection, so that no later piece follows a gap.
    pub(super) fn may_still_send(&mut self, frame: &Frame, reply: &LiveReply) -> bool {
        let Frame::Reply { run_id, .. } = frame else {
            return true;
        };
        let number = reply.number();
        let refused = self.live.get(run_id).is_some_and(|r| r.floor > number);
        if !refused
            && reply.state() != ReplyState::Dropped
            && self.store.live_run_is_of(run_id, &self.user)
        {
            return true;
        }
        self.live.entry(run_id.clone()).or_default().floor = number + 1;
        false
    }
}
