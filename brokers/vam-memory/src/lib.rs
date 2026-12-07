//! First-party HSP memory broker (`vam.memory`).
//!
//! Runs as its own process and talks to `vamd` over HSP. This build has the manifest, the flags,
//! UDS serve, the single-instance lock, the rules file, the per-tenant event log and derived
//! tables, and `rebuild`. The `remember` and `recall` tools are still refused (MB-4.3).

pub mod broker;
pub mod clock;
pub mod error;
pub mod manifest;
pub mod rebuild;
pub mod rules;
pub mod serve;
pub mod state;
pub mod store;
pub mod tools;

pub use broker::{MemoryBroker, NOT_BUILT};
pub use error::MemoryError;
