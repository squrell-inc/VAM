//! The SPDX 2.3 JSON bill of materials written next to a built image, made from the lock alone
//! so it lists exactly what the builder installed.

use serde_json::{json, Value};
use vam_spec::image_lock::ImageLock;

/// `created` is an RFC 3339 time the caller passes in, so the same lock and time give the same
/// document.
pub fn spdx(image_urn: &str, version: &str, lock: &ImageLock, created: &str) -> Value {
    let mut packages = Vec::new();
    let mut ids = Vec::new();
    let mut add = |id: String, name: &str, ver: &str, purl: String, checksum: Option<Value>| {
        let mut p = json!({
            "SPDXID": id,
            "name": name,
            "versionInfo": ver,
            "downloadLocation": "NOASSERTION",
            "filesAnalyzed": false,
            "licenseConcluded": "NOASSERTION",
            "licenseDeclared": "NOASSERTION",
            "copyrightText": "NOASSERTION",
            "externalRefs": [{
                "referenceCategory": "PACKAGE-MANAGER",
                "referenceType": "purl",
                "referenceLocator": purl,
            }],
        });
        if let Some(c) = checksum {
            p["checksums"] = json!([c]);
        }
        ids.push(id);
        packages.push(p);
    };
    if let Some(apt) = &lock.apt {
        for p in &apt.packages {
            add(
                spdx_id("apt", &p.name),
                &p.name,
                &p.version,
                format!("pkg:deb/debian/{}@{}?arch={}", p.name, p.version, p.arch),
                Some(json!({"algorithm": "SHA256", "checksumValue": p.sha256})),
            );
        }
    }
    for p in &lock.pip {
        let checksum = p
            .hashes
            .first()
            .and_then(|h| h.strip_prefix("sha256:"))
            .map(|h| json!({"algorithm": "SHA256", "checksumValue": h}));
        add(
            spdx_id("pip", &p.name),
            &p.name,
            &p.version,
            format!("pkg:pypi/{}@{}", p.name.to_ascii_lowercase(), p.version),
            checksum,
        );
    }
    for p in &lock.npm {
        add(
            spdx_id("npm", &p.name),
            &p.name,
            &p.version,
            format!("pkg:npm/{}@{}", p.name, p.version),
            None,
        );
    }
    let relationships: Vec<Value> = ids
        .iter()
        .map(|id| {
            json!({
                "spdxElementId": "SPDXRef-DOCUMENT",
                "relationshipType": "DESCRIBES",
                "relatedSpdxElement": id,
            })
        })
        .collect();
    json!({
        "spdxVersion": "SPDX-2.3",
        "dataLicense": "CC0-1.0",
        "SPDXID": "SPDXRef-DOCUMENT",
        "name": format!("{image_urn}@{version}"),
        "documentNamespace": format!("{image_urn}/{version}/{}", lock.recipe_hash),
        "creationInfo": {"created": created, "creators": ["Tool: vam-image-build"]},
        "packages": packages,
        "relationships": relationships,
    })
}

/// SPDX ids allow letters, digits, `.` and `-` only.
fn spdx_id(manager: &str, name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("SPDXRef-{manager}-{clean}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use vam_spec::image_lock::{AptLock, AptPackage, NpmLock, PipLock, SCHEMA};

    #[test]
    fn every_locked_package_is_described_with_a_purl() {
        let lock = ImageLock {
            schema: SCHEMA.into(),
            recipe_hash: "sha256:abc".into(),
            apt: Some(AptLock {
                suite: "trixie".into(),
                snapshot: "20261101T000000Z".into(),
                in_release_sha256: "a".repeat(64),
                packages: vec![AptPackage {
                    name: "libjq1".into(),
                    version: "1.7.1-6".into(),
                    arch: "amd64".into(),
                    filename: "pool/main/j/jq/libjq1.deb".into(),
                    sha256: "b".repeat(64),
                    size: 1,
                }],
            }),
            pip: vec![PipLock {
                name: "Requests".into(),
                version: "2.32.3".into(),
                hashes: vec![format!("sha256:{}", "c".repeat(64))],
            }],
            npm: vec![NpmLock {
                name: "@scope/pkg".into(),
                version: "1.0.0".into(),
                integrity: "sha512-x".into(),
            }],
        };
        let doc = spdx(
            "urn:vam:image:d/ns/n",
            "1.0.0",
            &lock,
            "2026-12-01T00:00:00Z",
        );
        let pkgs = doc["packages"].as_array().expect("packages");
        assert_eq!(pkgs.len(), 3);
        assert_eq!(
            pkgs[0]["externalRefs"][0]["referenceLocator"],
            "pkg:deb/debian/libjq1@1.7.1-6?arch=amd64"
        );
        assert_eq!(
            pkgs[1]["externalRefs"][0]["referenceLocator"],
            "pkg:pypi/requests@2.32.3"
        );
        assert_eq!(pkgs[2]["SPDXID"], "SPDXRef-npm--scope-pkg");
        assert_eq!(doc["relationships"].as_array().map(Vec::len), Some(3));
        assert_eq!(
            doc,
            spdx(
                "urn:vam:image:d/ns/n",
                "1.0.0",
                &lock,
                "2026-12-01T00:00:00Z"
            )
        );
    }
}
