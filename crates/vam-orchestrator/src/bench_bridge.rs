//! TEST ONLY (BB1): the bench bridge seam.
//!
//! A vamd built with the `bench-bridge` feature and started with `VAMD_BENCH_MCP_URL` sends MCP
//! traffic for exactly one fake URL, [`BENCH_URL`], to a loopback `http` server on the bench
//! runner. Nothing else changes: every other URL keeps the https-only, pinned rules of
//! [`crate::mcp_client::McpClient::connect`], the one place that calls [`map`]. OAuth discovery,
//! token exchange, marketplace fetches, the egress gate and web fetches never consult it.
//!
//! The feature is never in `default` and never enabled by another crate; the manifest and release
//! checks (`scripts/e2e/check-manifests.sh`, `check-release-gate.sh`, `check-vamd-build.sh`)
//! keep it out of release builds. A vamd built without it refuses to start when the setting is set.

use std::sync::OnceLock;

use url::{Host, Url};

/// The one URL the bridge answers. `.invalid` never resolves, so on any other node (or with the
/// setting unset) it fails at the pin.
pub const BENCH_URL: &str = "https://bench-bridge.invalid/mcp";

/// The setting that names the loopback bridge.
pub const ENV: &str = "VAMD_BENCH_MCP_URL";

/// The refusal for any value that is not a loopback `http` URL with a port and a path.
pub const USAGE: &str =
    "vamd: VAMD_BENCH_MCP_URL must be a loopback http URL such as http://127.0.0.1:PORT/mcp";

static ACTIVE: OnceLock<Url> = OnceLock::new();

/// Accepts only `http://127.0.0.1:PORT/path` or `http://[::1]:PORT/path`: an explicit port from 1
/// to 65535, a path, and no user info, query or fragment.
pub fn parse(raw: &str) -> Result<Url, &'static str> {
    if raw.is_empty() || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(USAGE);
    }
    let u = Url::parse(raw).map_err(|_| USAGE)?;
    if u.scheme() != "http" {
        return Err(USAGE);
    }
    let loopback = match u.host() {
        Some(Host::Ipv4(ip)) => ip == std::net::Ipv4Addr::LOCALHOST,
        Some(Host::Ipv6(ip)) => ip == std::net::Ipv6Addr::LOCALHOST,
        _ => false,
    };
    if !loopback {
        return Err(USAGE);
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(USAGE);
    }
    if u.query().is_some() || u.fragment().is_some() {
        return Err(USAGE);
    }
    if !has_explicit_port(raw, &u) {
        return Err(USAGE);
    }
    if u.path().is_empty() || u.path() == "/" {
        return Err(USAGE);
    }
    Ok(u)
}

/// `Url` drops a port equal to the scheme default (80), so read the authority as written.
fn has_explicit_port(raw: &str, u: &Url) -> bool {
    match u.port() {
        Some(0) => false,
        Some(_) => true,
        None => {
            let authority = raw
                .strip_prefix("http://")
                .and_then(|rest| rest.split('/').next())
                .unwrap_or_default();
            authority
                .rsplit_once(':')
                .is_some_and(|(_, port)| port == "80")
        }
    }
}

/// The setting from the environment: `Ok(None)` when it is not set, the parsed URL when it is
/// valid, [`USAGE`] for any other value (an empty one included).
pub fn from_env() -> Result<Option<Url>, &'static str> {
    match std::env::var_os(ENV) {
        None => Ok(None),
        Some(raw) => raw.to_str().ok_or(USAGE).and_then(parse).map(Some),
    }
}

/// The one startup warning of a bench node.
pub fn banner(target: &Url) -> String {
    format!("BENCH BRIDGE MODE: {BENCH_URL} is served by {target}; test node only")
}

/// Turns the mapping on for this process. Set once, at startup; later calls are ignored.
pub fn install(target: Url) {
    let _ = ACTIVE.set(target);
}

/// The loopback target for `url` when it is exactly [`BENCH_URL`] and the setting was accepted.
/// `None` for every other URL and on a node started without the setting.
pub fn map(url: &str) -> Option<Url> {
    if url != BENCH_URL {
        return None;
    }
    active()
}

fn active() -> Option<Url> {
    #[cfg(test)]
    if let Some(target) = test_seam::get() {
        return target;
    }
    ACTIVE.get().cloned()
}

/// Per-thread setting for unit tests, so tests in one binary never share the global.
#[cfg(test)]
pub(crate) mod test_seam {
    use std::cell::RefCell;

    thread_local! {
        static SET: RefCell<Option<Option<url::Url>>> = const { RefCell::new(None) };
    }

    /// `Some(url)`: the setting is accepted on this thread. `None`: no setting on this thread.
    pub(crate) fn set(target: Option<url::Url>) {
        SET.with(|s| *s.borrow_mut() = Some(target));
    }

    pub(super) fn get() -> Option<Option<url::Url>> {
        SET.with(|s| s.borrow().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_loopback_http_url_is_accepted() {
        for good in [
            "http://127.0.0.1:8765/mcp",
            "http://[::1]:8765/mcp",
            "http://127.0.0.1:1/x",
            "http://127.0.0.1:65535/bench/mcp",
            "http://127.0.0.1:80/mcp",
        ] {
            assert!(parse(good).is_ok(), "{good} was refused");
        }
        for bad in [
            "",
            " ",
            "https://127.0.0.1:8765/mcp",
            "http://localhost:8765/mcp",
            "http://10.0.0.1:8765/mcp",
            "http://0.0.0.0:8765/mcp",
            "http://127.0.0.2:8765/mcp",
            "http://bench-bridge.invalid:8765/mcp",
            "http://127.0.0.1/mcp",
            "http://127.0.0.1:0/mcp",
            "http://127.0.0.1:8765",
            "http://127.0.0.1:8765/",
            "http://user@127.0.0.1:8765/mcp",
            "http://user:pw@127.0.0.1:8765/mcp",
            "http://127.0.0.1:8765/mcp?x=1",
            "http://127.0.0.1:8765/mcp?",
            "http://127.0.0.1:8765/mcp#frag",
            "http://127.0.0.1:8765/mcp ",
            "127.0.0.1:8765/mcp",
            "http://127.0.0.1:99999/mcp",
        ] {
            assert_eq!(parse(bad), Err(USAGE), "{bad:?} was accepted");
        }
    }

    #[test]
    fn map_answers_only_the_exact_bench_url() {
        test_seam::set(Some(parse("http://127.0.0.1:9/mcp").unwrap()));
        assert_eq!(
            map(BENCH_URL).map(|u| u.to_string()).as_deref(),
            Some("http://127.0.0.1:9/mcp")
        );
        for other in [
            "http://bench-bridge.invalid/mcp",
            "https://bench-bridge.invalid/mcp/",
            "https://bench-bridge.invalid/other",
            "https://bench-bridge.invalid:443/mcp?x",
            "https://BENCH-BRIDGE.invalid/mcp",
            "https://mcp.linear.app/mcp",
        ] {
            assert!(map(other).is_none(), "{other}");
        }
        test_seam::set(None);
        assert!(map(BENCH_URL).is_none());
    }

    #[test]
    fn the_banner_names_the_url_and_the_target() {
        let line = banner(&parse("http://127.0.0.1:9/mcp").unwrap());
        assert_eq!(
            line,
            "BENCH BRIDGE MODE: https://bench-bridge.invalid/mcp is served by http://127.0.0.1:9/mcp; test node only"
        );
    }
}
