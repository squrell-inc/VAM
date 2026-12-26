//! What the pretend AWS service (`provider: aws-service`) makes of a signed request: it works the
//! signature out again from what arrived, as AWS does.
//!
//! This is its own code, not `vam-network`'s signer. The same known signatures check both, so one
//! mistake can't hide in the two.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// The website that a request is signed for. In process mode vamd reaches it on loopback, so the
/// `Host` line that arrives is not this one.
pub const HOST: &str = "shelf.objects.example";

/// A request that came with a signature.
#[derive(Debug, PartialEq, Eq)]
pub struct Signed {
    pub access_key_id: String,
    pub region: String,
    pub service: String,
    pub signature: String,
    /// The alias of the key that gives this signature.
    pub signed_by: Option<String>,
}

fn hash(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// RFC 2104.
fn hmac(key: &[u8], text: &str) -> Vec<u8> {
    let mut block = if key.len() > 64 {
        hash(key)
    } else {
        key.to_vec()
    };
    block.resize(64, 0);
    let pad = |with: u8, rest: &[u8]| {
        let mut bytes: Vec<u8> = block.iter().map(|b| b ^ with).collect();
        bytes.extend_from_slice(rest);
        hash(&bytes)
    };
    pad(0x5c, &pad(0x36, text.as_bytes()))
}

/// The path as a service other than S3 reads it: no empty parts, and every `%` encoded again. What
/// arrives holds no other character that needs it.
fn path_encoded_again(path: &str) -> String {
    let parts: Vec<_> = path.split('/').filter(|part| !part.is_empty()).collect();
    let end = if path.len() > 1 && path.ends_with('/') {
        "/"
    } else {
        ""
    };
    format!("/{}{end}", parts.join("/")).replace('%', "%25")
}

/// Checks a request for `host`. `headers` have small names. `None` when it isn't signed.
pub fn read(
    host: &str,
    method: &str,
    target: &str,
    headers: &BTreeMap<String, String>,
    body: &[u8],
    keys: &BTreeMap<String, String>,
) -> Option<Signed> {
    let line = headers
        .get("authorization")?
        .strip_prefix("AWS4-HMAC-SHA256 ")?;
    let part = |name: &str| {
        let mut parts = line.split(", ");
        parts.find_map(|part| part.strip_prefix(name)?.strip_prefix('='))
    };
    let (credential, names) = (part("Credential")?, part("SignedHeaders")?);
    let signature = part("Signature")?.to_string();
    let mut credential = credential.splitn(2, '/');
    let access_key_id = credential.next()?.to_string();
    let scope = credential.next()?;
    let [day, region, service, _] = scope.split('/').collect::<Vec<_>>()[..] else {
        return None;
    };

    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let path = if service == "s3" {
        path.to_string()
    } else {
        path_encoded_again(path)
    };
    let mut query: Vec<_> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| pair.split_once('=').unwrap_or((pair, "")))
        .collect();
    query.sort_unstable();
    let query: Vec<_> = query.iter().map(|(n, v)| format!("{n}={v}")).collect();
    let mut lines = String::new();
    for name in names.split(';') {
        let value = match name {
            "host" => host,
            _ => headers.get(name)?,
        };
        let words: Vec<_> = value.split_whitespace().collect();
        lines.push_str(&format!("{name}:{}\n", words.join(" ")));
    }
    let request = format!(
        "{method}\n{path}\n{}\n{lines}\n{names}\n{}",
        query.join("&"),
        hex(&hash(body))
    );
    let text = format!(
        "AWS4-HMAC-SHA256\n{}\n{scope}\n{}",
        headers.get("x-amz-date")?,
        hex(&hash(request.as_bytes()))
    );
    let signed_by = keys.iter().find_map(|(alias, secret)| {
        let mut key = hmac(format!("AWS4{secret}").as_bytes(), day);
        for part in [region, service, "aws4_request"] {
            key = hmac(&key, part);
        }
        (hex(&hmac(&key, &text)) == signature).then(|| alias.clone())
    });
    Some(Signed {
        access_key_id,
        region: region.into(),
        service: service.into(),
        signature,
        signed_by,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// Made with Amazon's own library: `testdata/make_aws_signatures.py` in `vam-network`.
    #[test]
    fn it_reads_requests_that_amazons_own_library_signed() {
        let known: Value = serde_json::from_str(include_str!(
            "../../vam-network/testdata/aws_signatures.json"
        ))
        .unwrap();
        let text = |value: &Value| value.as_str().unwrap().to_string();
        let keys = BTreeMap::from([("the-key".to_string(), text(&known["secret"]))]);
        let wrong = BTreeMap::from([("another".to_string(), "another".to_string())]);
        let cases = known["cases"].as_array().unwrap();
        assert!(cases.len() >= 5);
        for case in cases {
            let url = text(&case["sent_url"]);
            let (host, target) = url
                .strip_prefix("https://")
                .and_then(|rest| rest.split_once('/'))
                .unwrap();
            let mut headers: BTreeMap<_, _> = case["headers"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, value)| (name.to_ascii_lowercase(), text(value)))
                .collect();
            let body = text(&case["body"]);
            let time = match case["time"].as_u64().unwrap() {
                1_798_761_845 => "20270101T000405Z",
                1_767_225_600 => "20260101T000000Z",
                other => panic!("write {other} here as a date"),
            };
            headers.insert("x-amz-date".into(), time.into());
            headers.insert("x-amz-content-sha256".into(), hex(&hash(body.as_bytes())));
            headers.insert("authorization".into(), text(&case["authorization"]));
            let read = |keys| {
                let target = format!("/{target}");
                let method = text(&case["method"]);
                super::read(host, &method, &target, &headers, body.as_bytes(), keys).unwrap()
            };
            assert_eq!(read(&keys).signed_by.as_deref(), Some("the-key"), "{case}");
            assert_eq!(read(&wrong).signed_by, None);
            assert_eq!(read(&keys).service, text(&case["service"]));
        }
    }
}
