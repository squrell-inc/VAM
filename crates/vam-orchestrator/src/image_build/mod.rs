//! Building an image listing on the node (I3 W4). The builder never trusts a download: the host
//! fetches every file the `Vamfile.lock` names, checks each hash, and the install runs from
//! those verified files only, in a microVM with no network device.
//!
//! This module holds the host side that needs no VM: verified fetching ([`fetch`]), the work disk,
//! the builder behind a driver trait, and the SBOM.

// Nothing outside the tests calls into this yet: the build queue that does is W5, and the
// Firecracker driver that runs the install follows in this wave.
#![cfg_attr(not(test), allow(dead_code))]

pub mod admit;
pub mod build;
pub mod deps;
pub mod driver;
pub mod fetch;
pub mod firecracker;
pub mod runner;
pub mod sbom;
pub mod service;
pub mod workdisk;
