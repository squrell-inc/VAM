//! Where a saved-again turn first came from (run names, RN-R1 to R6). The recorder's view of each
//! turn the model can still see, and the one rule that says a new turn is an old one saved again.
//! No message text is kept here.

use vam_storage::sha256_hex;
use vam_storage::thread_log::{Origin, Record, WireMessage};

/// What RN-R2 compares, besides the message digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Turn {
    /// A tool result: its call id.
    ToolResult(String),
    /// An agent turn with calls: the digest of `(id, tool, arguments)`, in order.
    Calls(String),
    Other,
}

impl Turn {
    pub(super) fn of(wire: &WireMessage) -> Self {
        match wire.role.as_str() {
            "tool" => Turn::ToolResult(wire.tool_call_id.clone()),
            "assistant" if !wire.tool_calls.is_empty() => {
                let calls = serde_json::to_string(&wire.tool_calls).unwrap_or_default();
                Turn::Calls(sha256_hex(calls.as_bytes()))
            }
            _ => Turn::Other,
        }
    }
}

/// One message the model would see next.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Entry {
    pub(super) seq: u64,
    pub(super) sha: String,
    /// Where the turn was first saved; `None` when that cannot be read, and for a summary.
    pub(super) first: Option<Origin>,
    pub(super) turn: Turn,
    /// A compaction summary: it is not a turn, so it never gives or gets an origin.
    pub(super) summary: bool,
}

impl Entry {
    pub(super) fn summary(seq: u64, sha: String) -> Self {
        Self {
            seq,
            sha,
            first: None,
            turn: Turn::Other,
            summary: true,
        }
    }

    /// The entry of a turn read back from the log.
    pub(super) fn logged(seq: u64, wire: &WireMessage, sha: String, record: &Record) -> Self {
        Self {
            seq,
            sha,
            first: record.first_place(),
            turn: Turn::of(wire),
            summary: false,
        }
    }

    fn same_turn(&self, sha: &str, turn: &Turn) -> bool {
        if self.sha == sha {
            return true;
        }
        match (&self.turn, turn) {
            (Turn::ToolResult(a), Turn::ToolResult(b)) => a == b,
            (Turn::Calls(a), Turn::Calls(b)) => a == b,
            _ => false,
        }
    }
}

/// The origins of the turns `new[start..]`, which are saved again over `old`, the turns the
/// model could still see: place by place, up to the first pair that is not the same turn.
/// A matched turn whose first place cannot be read gets none, and the walk goes on.
pub(super) fn copied_origins(
    old: &[Entry],
    new: &[(String, Turn)],
    start: usize,
) -> Vec<Option<Origin>> {
    let mut origins = vec![None; new.len().saturating_sub(start)];
    let places = old.iter().zip(new).skip(start);
    for (origin, (entry, (sha, turn))) in origins.iter_mut().zip(places) {
        if entry.summary || !entry.same_turn(sha, turn) {
            break;
        }
        origin.clone_from(&entry.first);
    }
    origins
}
