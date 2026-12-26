//! One request to the storage at a time, and none with settings that were replaced (DS-R606, R615).

use std::collections::HashMap;
use std::sync::Mutex;

use tokio::sync::Notify;

/// What a look at a set's folder since vamd started has shown (DS-R645).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Looked {
    /// Every folder there has a row.
    AllKnown,
    /// A folder has no row: VAM lost notes of its own.
    Unknown,
}

/// Kept with the database whose settings it guards.
#[derive(Debug, Default)]
pub struct Line {
    /// Held during each request. A change of the settings holds it from its test to its write.
    pub(crate) turn: tokio::sync::Mutex<()>,
    /// Wakes the sender.
    pub(crate) wake: Notify,
    /// Held during a round, so that two never overlap.
    pub(crate) round: Mutex<()>,
    /// By set. In memory on purpose: a start looks again.
    looked: Mutex<HashMap<String, Looked>>,
    /// What agents ask for, by what their skills are. Reading it unpacks archives.
    pub(crate) needs: Mutex<HashMap<String, vam_storage::copy_format::Needs>>,
}

impl Line {
    pub(crate) fn looked(&self, set: &str) -> Option<Looked> {
        let looked = self.looked.lock().unwrap_or_else(|p| p.into_inner());
        looked.get(set).copied()
    }

    pub(crate) fn note_look(&self, set: &str, seen: Looked) {
        let mut looked = self.looked.lock().unwrap_or_else(|p| p.into_inner());
        looked.insert(set.to_string(), seen);
    }
}
