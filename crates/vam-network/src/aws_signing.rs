//! Signs a finished request with an AWS key (AWS Signature Version 4).
//!
//! [`sign_aws`] is the last change to a request: it also puts the address into AWS's own encoding
//! and sets the headers that AWS reads for the signature, so what is signed is what leaves. The
//! key is never sent. [`SignatureMemory`] keeps the last signatures of a session, because AWS
//! repeats a signature in some errors and the agent must not read it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::Digest;
use vam_security::secret_forms::SecretRedactor;
use vam_spec::secret_auth::SecretAuth;
use vam_spec::v1::{EgressRequest, EgressResponse, SecretBinding};
use zeroize::Zeroizing;

use crate::error::VamNetworkError;
use crate::secrets::{hex_encode, hmac_sha256};

const ALGORITHM: &str = "AWS4-HMAC-SHA256";
/// These read the path as it is sent. Every other service reads it encoded once more.
const PATH_AS_SENT: [&str; 3] = ["s3", "s3-outposts", "s3-object-lambda"];
/// How many signatures of one secret are remembered.
const REMEMBERED: usize = 32;
/// The longest header name that a refusal repeats.
const SHOWN_NAME: usize = 64;

fn refused(reason: String) -> VamNetworkError {
    VamNetworkError::EgressForbidden { reason }
}

/// Signs `request` with the secret access key `secret`, as the key type `auth` says, and returns
/// the signature. `repeated` holds the header lines beyond the first of their name, for which the
/// request's map has no room. Any header `Authorization` is replaced.
pub fn sign_aws(
    request: &mut EgressRequest,
    repeated: &[(String, String)],
    auth: &SecretAuth,
    secret: &str,
    now: SystemTime,
) -> Result<String, VamNetworkError> {
    let SecretAuth::Aws {
        access_key_id,
        region,
        service,
    } = auth
    else {
        return Err(VamNetworkError::Internal(
            "this key type doesn't sign".to_string(),
        ));
    };
    check_signed_headers(&request.headers, repeated)?;
    let url = reqwest::Url::parse(&request.url).map_err(|_| refused("Invalid URL".to_string()))?;
    let host = match (url.host_str(), url.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_string(),
        (None, _) => return Err(refused("Invalid URL".to_string())),
    };
    let time = timestamp(now)?;
    let day = &time[..8];
    let body_hash = sha256_hex(&request.body);

    let path = encoded_path(url.path());
    let query = Query::of(url.query().unwrap_or_default());
    let shown_query = match query.sent() {
        sent if sent.is_empty() => sent,
        sent => format!("?{sent}"),
    };
    request.url = format!("{}://{host}{path}{shown_query}", url.scheme());
    request.method.make_ascii_uppercase();
    for (name, value) in [
        ("Host", Some(host)),
        ("x-amz-date", Some(time.clone())),
        ("x-amz-content-sha256", Some(body_hash.clone())),
        ("x-amz-security-token", None),
        ("Authorization", None),
    ] {
        let headers = &mut request.headers;
        headers.retain(|sent, _| !sent.eq_ignore_ascii_case(name));
        headers.extend(value.map(|value| (name.to_string(), value)));
    }

    let signed_path = if PATH_AS_SENT.contains(&service.as_str()) {
        path
    } else {
        encoded_again(&path)
    };
    let (names, lines) = signed_headers(&request.headers);
    let canonical = format!(
        "{}\n{signed_path}\n{}\n{lines}\n{names}\n{body_hash}",
        request.method,
        query.sorted()
    );
    let scope = format!("{day}/{region}/{service}/aws4_request");
    let to_sign = format!(
        "{ALGORITHM}\n{time}\n{scope}\n{}",
        sha256_hex(canonical.as_bytes())
    );
    let key = signing_key(secret, day, region, service);
    let signature = hex_encode(&hmac_sha256(&*key, to_sign.as_bytes()));
    request.headers.insert(
        "Authorization".to_string(),
        format!(
            "{ALGORITHM} Credential={access_key_id}/{scope}, SignedHeaders={names}, Signature={signature}"
        ),
    );
    Ok(signature)
}

fn signing_key(secret: &str, day: &str, region: &str, service: &str) -> Zeroizing<[u8; 32]> {
    const START: &str = "AWS4";
    // Enough room from the start, so no copy of the key is left behind.
    let mut first = Zeroizing::new(Vec::with_capacity(START.len() + secret.len()));
    first.extend_from_slice(START.as_bytes());
    first.extend_from_slice(secret.as_bytes());
    let mut key = Zeroizing::new(hmac_sha256(&first, day.as_bytes()));
    for part in [region, service, "aws4_request"] {
        key = Zeroizing::new(hmac_sha256(&*key, part.as_bytes()));
    }
    key
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(&sha2::Sha256::digest(bytes))
}

/// `20260102T030405Z`.
fn timestamp(now: SystemTime) -> Result<String, VamNetworkError> {
    let at = now
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_secs()).ok())
        .and_then(|seconds| time::OffsetDateTime::from_unix_timestamp(seconds).ok())
        .ok_or_else(|| VamNetworkError::Internal("the clock can't be read".to_string()))?;
    Ok(format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    ))
}

/// `host`, `content-type` and every `x-amz-` header.
fn is_signed(name: &str) -> bool {
    const START: &str = "x-amz-";
    let starts = |name: &str| {
        name.get(..START.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(START))
    };
    name.eq_ignore_ascii_case("host") || name.eq_ignore_ascii_case("content-type") || starts(name)
}

/// Refuses a signed header that AWS could read in two ways, and a body sent in pieces.
fn check_signed_headers(
    headers: &HashMap<String, String>,
    repeated: &[(String, String)],
) -> Result<(), VamNetworkError> {
    let lines = repeated.iter().map(|(name, value)| (name, value));
    let mut seen = std::collections::HashSet::new();
    for (name, value) in headers.iter().chain(lines).filter(|(n, _)| is_signed(n)) {
        let shown: String = name.escape_default().take(SHOWN_NAME).collect();
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(refused(format!(
                "secret_not_signed: the header `{shown}` comes twice. Send it once"
            )));
        }
        let printable = |text: &str| text.bytes().all(|b| (0x20..=0x7e).contains(&b));
        if !printable(name) || !printable(value) {
            return Err(refused(format!(
                "secret_not_signed: the header `{shown}` may have only printable ASCII characters"
            )));
        }
        let in_pieces = value.trim().get(..10);
        if name.eq_ignore_ascii_case("x-amz-content-sha256")
            && in_pieces.is_some_and(|start| start.eq_ignore_ascii_case("STREAMING-"))
        {
            return Err(refused(
                "secret_not_signed: `x-amz-content-sha256` says that the body is sent in pieces. Send the plain file, without this header".to_string(),
            ));
        }
    }
    Ok(())
}

/// The names (`a;b`) and the lines of the signed headers, in AWS's order.
fn signed_headers(headers: &HashMap<String, String>) -> (String, String) {
    let mut signed: Vec<_> = headers
        .iter()
        .filter(|(name, _)| is_signed(name))
        .map(|(name, value)| {
            let words: Vec<_> = value.split(' ').filter(|word| !word.is_empty()).collect();
            (name.to_ascii_lowercase(), words.join(" "))
        })
        .collect();
    signed.sort();
    let names: Vec<_> = signed.iter().map(|(name, _)| name.as_str()).collect();
    let lines = signed
        .iter()
        .map(|(name, value)| format!("{name}:{value}\n"));
    (names.join(";"), lines.collect())
}

fn unencoded(text: &str) -> Vec<u8> {
    let digit = |b: Option<&u8>| b.and_then(|b| char::from(*b).to_digit(16));
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        match (byte, digit(bytes.get(at + 1)), digit(bytes.get(at + 2))) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            _ => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

/// AWS's encoding: every byte but letters, digits and `-_.~` as `%XX`.
fn encoded(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn encoded_path(path: &str) -> String {
    let parts: Vec<_> = path.split('/').map(|p| encoded(&unencoded(p))).collect();
    parts.join("/")
}

/// The path as most services sign it: repeated `/` count as one, and each part is encoded again.
fn encoded_again(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for (index, part) in path.split('/').enumerate() {
        if index > 0 && !out.ends_with('/') {
            out.push('/');
        }
        out.push_str(&encoded(part.as_bytes()));
    }
    out
}

/// The query's names and values, encoded. A name without `=` has no value.
struct Query(Vec<(String, Option<String>)>);

impl Query {
    fn of(query: &str) -> Self {
        let clean = |text: &str| encoded(&unencoded(&text.replace('+', " ")));
        let pairs = query.split('&').filter(|pair| !pair.is_empty());
        Self(
            pairs
                .map(|pair| match pair.split_once('=') {
                    Some((name, value)) => (clean(name), Some(clean(value))),
                    None => (clean(pair), None),
                })
                .collect(),
        )
    }

    fn sent(&self) -> String {
        let pairs = self.0.iter().map(|(name, value)| match value {
            Some(value) => format!("{name}={value}"),
            None => name.clone(),
        });
        pairs.collect::<Vec<_>>().join("&")
    }

    fn sorted(&self) -> String {
        let mut pairs: Vec<_> = self
            .0
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_deref().unwrap_or_default()))
            .collect();
        pairs.sort_unstable();
        let pairs = pairs.iter().map(|(name, value)| format!("{name}={value}"));
        pairs.collect::<Vec<_>>().join("&")
    }
}

/// Held with a signed request until its answer is cleaned: its signature is remembered for as long,
/// however many others are made meanwhile.
pub struct SignatureInUse {
    _signature: Arc<String>,
}

impl std::fmt::Debug for SignatureInUse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignatureInUse").finish_non_exhaustive()
    }
}

/// The last signatures of a session, by secret. Clones share them. Only in memory.
#[derive(Clone, Default)]
pub struct SignatureMemory(Arc<Mutex<HashMap<String, Vec<Arc<String>>>>>);

impl std::fmt::Debug for SignatureMemory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignatureMemory").finish_non_exhaustive()
    }
}

impl SignatureMemory {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Vec<Arc<String>>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Call it before the signed request leaves.
    pub fn remember(&self, secret_ref: &str, signature: String) -> SignatureInUse {
        let signature = Arc::new(signature);
        let mut all = self.lock();
        let of_secret = all.entry(secret_ref.to_string()).or_default();
        of_secret.push(Arc::clone(&signature));
        let mut too_many = of_secret.len().saturating_sub(REMEMBERED);
        of_secret.retain(|old| {
            let forget = too_many > 0 && Arc::strong_count(old) == 1;
            too_many = too_many.saturating_sub(1);
            !forget
        });
        SignatureInUse {
            _signature: signature,
        }
    }

    /// What removes the signatures of `secret_ref` from a text, or `None` when there are none.
    pub fn redactor(&self, secret_ref: &str, replacement: &str) -> Option<SecretRedactor> {
        let all = self.lock();
        let signatures: Vec<&str> = all.get(secret_ref)?.iter().map(|s| s.as_str()).collect();
        Some(SecretRedactor::with_replacement(&signatures, replacement))
    }

    /// Puts the stand-in in place of each remembered signature in an answer.
    pub(crate) fn scrub(&self, response: &mut EgressResponse, bindings: &[SecretBinding]) {
        for binding in bindings {
            let Some(redactor) = self.redactor(&binding.secret_ref, &binding.placeholder) else {
                continue;
            };
            for value in response.headers.values_mut() {
                *value = redactor.redact_str(value).into_owned();
            }
            response.body = redactor.redact_bytes(&response.body).into_owned();
        }
    }
}

#[cfg(test)]
#[path = "aws_signing_tests.rs"]
pub(crate) mod tests;
