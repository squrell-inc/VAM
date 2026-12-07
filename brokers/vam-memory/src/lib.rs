//! First-party HSP memory broker (`vam.memory`).
//!
//! Runs as its own process and talks to `vamd` over HSP. This wave is the stub: the manifest, the
//! flags, UDS serve, the single-instance lock, and `Register` and `ListTools` for both tools.
//! Every `Invoke` is refused, so the end-to-end scenarios for the broker fail at the step that
//! needs it, not while arranging.

pub mod broker;
pub mod error;
pub mod manifest;
pub mod serve;
pub mod state;
pub mod tools;

pub use broker::{MemoryBroker, NOT_BUILT};
pub use error::MemoryError;
