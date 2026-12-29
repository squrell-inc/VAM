//! First-party HSP memory broker (`vam.memory`).
//!
//! Runs as its own process and talks to `vamd` over HSP. It keeps what a person told an agent as an
//! append-only event log per tenant (`store`), checked by locked rules in code (`gate`) and the
//! node's rules file (`rules`). `remember` saves, forgets, pins and unpins; `recall` is a keyword
//! search (with the org's embedding model, a hybrid of keyword and vector search) only vamd calls; `ingest` keeps a person's own message as an episode, also only vamd;
//! `suggest` answers the facts that fit a message, also only vamd; `list` answers what is kept about
//! one person and `change` corrects, shares or pins one of their facts, both also only vamd.

pub mod bench;
pub mod brief;
pub mod broker;
pub mod change;
pub mod cleanup;
pub mod cli;
pub mod clock;
pub mod embed;
pub mod erase;
pub mod error;
pub mod gate;
#[cfg(feature = "bench")]
pub mod import;
pub mod ingest;
pub mod list;
pub mod manifest;
pub mod rebuild;
pub mod recall;
pub mod remember;
pub mod rules;
pub mod serve;
pub mod similar;
pub mod state;
pub mod store;
pub mod suggest;
#[cfg(test)]
pub(crate) mod testkit;
pub mod tools;
pub mod usage;

pub use broker::MemoryBroker;
pub use error::{MemoryError, ToolError};
