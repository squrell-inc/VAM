//! `AgentSpec.image_ref`: the VAM image an agent version boots.
//!
//! Authors write the short form `"vam/node:1"`. It stands for the image `vam/node` at major
//! version 1, held by the node under the Squrell registry. The stored form is an ordinary
//! `ResourceRef` (`urn:vam:image:<registry>/<namespace>/<name>`, exact version), so it travels,
//! diffs and pins like any other ref. A node matches a ref to a held image by its short name.

use crate::v1::{ResourceId, ResourceRef, Version};

/// The registry the curated images are released under.
pub const IMAGE_REGISTRY: &str = "vam.squrell.dev";

const URN_PREFIX: &str = "urn:vam:image:";

/// `"vam/node:1"` as a pinned ref: `urn:vam:image:vam.squrell.dev/vam/node` at `1.0.0`.
pub fn short_to_ref(short: &str) -> Result<ResourceRef, String> {
    let short = short.trim();
    let (name, tag) = short
        .rsplit_once(':')
        .ok_or_else(|| format!("image '{short}' must look like 'vam/node:1' (name and version)"))?;
    let major: i32 = tag
        .parse()
        .map_err(|_| format!("image '{short}': the version after ':' must be a whole number"))?;
    let mut parts = name.split('/');
    let (Some(ns), Some(leaf), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(format!(
            "image '{short}' must look like 'vam/node:1' (namespace/name:version)"
        ));
    };
    let slug = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    };
    if !slug(ns) || !slug(leaf) {
        return Err(format!(
            "image '{short}': namespace and name use lowercase letters, digits, '-' and '_'"
        ));
    }
    Ok(ResourceRef {
        resource_id: Some(ResourceId {
            urn: format!("{URN_PREFIX}{IMAGE_REGISTRY}/{ns}/{leaf}"),
        }),
        version: Some(Version {
            major,
            minor: 0,
            patch: 0,
            prerelease: String::new(),
            build: String::new(),
        }),
        digest: None,
        locators: vec![],
    })
}

/// The short name (`"vam/node:1"`) a node matches against its held images. `None` when the ref
/// is not an image URN or has no version.
pub fn ref_to_short(image_ref: &ResourceRef) -> Option<String> {
    let urn = &image_ref.resource_id.as_ref()?.urn;
    let path = urn.strip_prefix(URN_PREFIX)?;
    let (_registry, rest) = path.split_once('/')?;
    let major = image_ref.version.as_ref()?.major;
    Some(format!("{rest}:{major}"))
}

/// Why an `image_ref` is not acceptable on an agent, or `None`.
pub fn problem(image_ref: &ResourceRef) -> Option<String> {
    let urn = image_ref
        .resource_id
        .as_ref()
        .map(|r| r.urn.as_str())
        .unwrap_or("");
    if !urn.starts_with(URN_PREFIX) {
        return Some(format!(
            "image_ref must be an image URN (urn:vam:image:...) or a short name like 'vam/node:1', got '{urn}'"
        ));
    }
    if image_ref.version.is_none() {
        return Some(
            "image_ref needs a version: a released agent version always boots the same image"
                .into(),
        );
    }
    if ref_to_short(image_ref).is_none() {
        return Some(format!(
            "image_ref '{urn}' must be urn:vam:image:<registry>/<namespace>/<name>"
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_form_round_trips() {
        let r = short_to_ref("vam/node:1").unwrap();
        assert_eq!(
            r.resource_id.as_ref().unwrap().urn,
            "urn:vam:image:vam.squrell.dev/vam/node"
        );
        assert_eq!(ref_to_short(&r).as_deref(), Some("vam/node:1"));
        assert!(problem(&r).is_none());
    }

    #[test]
    fn bad_short_forms_are_refused() {
        for bad in [
            "vam/node",
            "node:1",
            "vam/node:x",
            "a/b/c:1",
            "Vam/node:1",
            ":1",
        ] {
            assert!(short_to_ref(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_floating_or_foreign_ref_has_a_problem() {
        let mut r = short_to_ref("vam/base:2").unwrap();
        r.version = None;
        assert!(problem(&r).unwrap().contains("needs a version"));
        let skill = ResourceRef {
            resource_id: Some(ResourceId {
                urn: "urn:vam:skill:vam.squrell.dev/vam/base".into(),
            }),
            ..Default::default()
        };
        assert!(problem(&skill).unwrap().contains("image URN"));
    }
}
