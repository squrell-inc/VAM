//! E2E scenarios: typed formats, the catalog check, and the seams the runner engine builds on.
//!
//! This crate never depends on `vam-orchestrator`, `vam-core` or `vam-runtime` (S5).

pub mod api;
pub mod aws_service;
pub mod bench;
pub mod bench_card;
pub mod bench_slice;
pub mod catalog;
pub mod check;
pub mod copies_read;
pub mod docs;
pub mod driver;
pub mod engine;
pub mod events;
pub mod forms;
pub mod git_server;
pub mod grid;
pub mod lint;
pub mod live;
pub mod mock;
pub mod object_storage;
pub mod release_server;
pub mod report;
pub mod run_cmd;
pub mod runner;
pub mod scenario;
pub mod terminal;
pub mod token_service;
pub mod usage;
pub mod vamd;
pub mod vmm_probe;
pub mod world;
