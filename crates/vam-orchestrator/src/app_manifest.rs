//! The `page.json` manifest of an app page, checked with this node's handler time limit. The
//! rules live in [`vam_spec::app_manifest`], so the node and the agent's machine use the same
//! code.

use serde_json::Value;

pub use vam_spec::app_manifest::*;

/// The longest handler time the manifest may ask for (`VAMD_APP_CALL_MAX_SECS`, default 30).
pub fn call_max_secs() -> u64 {
    std::env::var("VAMD_APP_CALL_MAX_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v >= 1)
        .unwrap_or(DEFAULT_CALL_MAX_SECS)
}

/// [`vam_spec::app_manifest::validate`] with this node's [`call_max_secs`].
pub fn validate(manifest: &Value) -> Result<AppManifest, ManifestError> {
    vam_spec::app_manifest::validate(manifest, call_max_secs())
}
