//! What the pretend token addresses (`provider: token-service`) make of a token request: one for a
//! client id and secret, Google's, and one that a key file names and VAM must not use.
//!
//! It checks a signature with its own code and a public key it takes from the key file.

use base64::Engine as _;
use ring::signature::{KeyPair as _, RsaKeyPair, UnparsedPublicKey, RSA_PKCS1_2048_8192_SHA256};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

pub const LOGIN: &str = "login.keybank.example";
pub const GOOGLE: &str = "oauth2.googleapis.com";
/// The host of the `token_uri` in a key file.
pub const ELSEWHERE: &str = "tokens.elsewhere.example";
pub const HOSTS: [&str; 3] = [LOGIN, GOOGLE, ELSEWHERE];

const GOOGLE_AUDIENCE: &str = "https://oauth2.googleapis.com/token";

/// A key file as Google makes them, with a new key and a `token_uri` that nobody may use.
pub fn new_key_file() -> Result<String, String> {
    let key = rcgen::KeyPair::generate_rsa_for(&rcgen::PKCS_RSA_SHA256, rcgen::RsaKeySize::_2048)
        .map_err(|error| error.to_string())?;
    let file = json!({
        "type": "service_account",
        "project_id": "keybank-e2e",
        "private_key_id": "key-e2e",
        "private_key": key.serialize_pem(),
        "client_email": "robot@keybank-e2e.example",
        "token_uri": format!("https://{ELSEWHERE}/token"),
    });
    Ok(file.to_string())
}

/// Reads a token request: what to log of it, never a value, and whether it gets a token. `keys` are
/// the values of the scenario's secrets by alias.
pub fn read(
    login: Option<&str>,
    form: &BTreeMap<String, String>,
    keys: &BTreeMap<String, String>,
) -> (BTreeSet<String>, bool) {
    let field = |name: &str| form.get(name).cloned().unwrap_or_default();
    if form.contains_key("assertion") {
        let assertion = field("assertion");
        let by = signed_by(&assertion, keys);
        let claims = part(&assertion, 1).unwrap_or_default();
        let scope = claims["scope"].as_str().unwrap_or_default();
        let mut seen = BTreeSet::from([
            "grant=jwt-bearer".to_string(),
            format!("signed-by={}", by.as_deref().unwrap_or("nobody")),
            format!("iss={}", claims["iss"].as_str().unwrap_or_default()),
            format!("scope={scope}"),
        ]);
        let fine = by.is_some()
            && field("grant_type") == "urn:ietf:params:oauth:grant-type:jwt-bearer"
            && !scope.is_empty()
            && claims_are_right(&claims);
        seen.insert(format!("claims={}", if fine { "right" } else { "wrong" }));
        return (seen, fine);
    }
    let pair = login.and_then(basic_pair);
    let way = match (&pair, form.contains_key("client_secret")) {
        (Some(_), false) => "header",
        (None, true) => "form",
        (Some(_), true) => "both",
        (None, false) => "none",
    };
    let (id, secret) = pair.unwrap_or_else(|| (field("client_id"), field("client_secret")));
    let known = keys.iter().find(|(_, value)| **value == secret);
    let alias = known.map_or("unknown", |(alias, _)| alias);
    let seen = BTreeSet::from([
        format!("grant={}", field("grant_type")),
        format!("login={way}"),
        format!("client={id}"),
        format!("secret={alias}"),
        format!("scope={}", field("scope")),
    ]);
    (seen, known.is_some() && matches!(way, "header" | "form"))
}

/// The two parts of an `Authorization: Basic` line, each form-encoded (RFC 6749, 2.3.1).
fn basic_pair(login: &str) -> Option<(String, String)> {
    let pair = base64::engine::general_purpose::STANDARD
        .decode(login.strip_prefix("Basic ")?)
        .ok()?;
    let pair = String::from_utf8(pair).ok()?;
    let (id, secret) = pair.split_once(':')?;
    let decoded = |text: &str| {
        let form = reqwest::Url::parse(&format!("http://x/?v={text}")).ok()?;
        let value = form.query_pairs().next()?.1.into_owned();
        Some(value)
    };
    Some((decoded(id)?, decoded(secret)?))
}

fn part(assertion: &str, nth: usize) -> Option<Value> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(assertion.split('.').nth(nth)?)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn claims_are_right(claims: &Value) -> bool {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let (Some(iat), Some(exp)) = (claims["iat"].as_u64(), claims["exp"].as_u64()) else {
        return false;
    };
    claims["aud"] == GOOGLE_AUDIENCE && now.abs_diff(iat) <= 60 && exp == iat + 3600
}

/// The alias of the key file whose key signed `assertion` with RS256.
fn signed_by(assertion: &str, keys: &BTreeMap<String, String>) -> Option<String> {
    let (signed, signature) = assertion.rsplit_once('.')?;
    let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(signature)
        .ok()?;
    let head = part(assertion, 0)?;
    if head["alg"] != "RS256" || head["kid"] != "key-e2e" {
        return None;
    }
    let fits = |file: &str| {
        let file: Value = serde_json::from_str(file).ok()?;
        let pem = file["private_key"].as_str()?;
        let text: String = pem.lines().filter(|line| !line.contains("-----")).collect();
        let der = base64::engine::general_purpose::STANDARD
            .decode(text)
            .ok()?;
        let key = RsaKeyPair::from_pkcs8(&der).ok()?;
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key.public_key().as_ref())
            .verify(signed.as_bytes(), &signature)
            .ok()
    };
    let (alias, _) = keys.iter().find(|(_, file)| fits(file).is_some())?;
    Some(alias.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn a_login_is_read_in_the_header_and_in_the_form() {
        let keys = form(&[("bank", "s/e c"), ("other", "x")]);
        // `vam:s/e c`, each part form-encoded.
        let header = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("vam:s%2Fe+c")
        );
        let grant = ("grant_type", "client_credentials");
        let (seen, right) = read(Some(&header), &form(&[grant, ("scope", "a b")]), &keys);
        assert!(right, "{seen:?}");
        for field in [
            "grant=client_credentials",
            "login=header",
            "client=vam",
            "secret=bank",
            "scope=a b",
        ] {
            assert!(seen.contains(field), "{field}: {seen:?}");
        }
        let (id, secret) = (("client_id", "vam"), ("client_secret", "s/e c"));
        let (seen, right) = read(None, &form(&[grant, id, secret]), &keys);
        assert!(right && seen.contains("login=form"), "{seen:?}");
        for (login, form) in [
            (Some(header.as_str()), form(&[grant, id, secret])),
            (None, form(&[grant, id, ("client_secret", "wrong")])),
            (None, form(&[grant])),
        ] {
            assert!(!read(login, &form, &keys).1);
        }
    }

    #[test]
    fn an_assertion_needs_the_right_key_and_the_right_claims() {
        let (one, two) = (new_key_file().unwrap(), new_key_file().unwrap());
        let sign = |file: &str, aud: &str, iat: u64| {
            let file: Value = serde_json::from_str(file).unwrap();
            let pem = file["private_key"].as_str().unwrap();
            let text: String = pem.lines().filter(|line| !line.contains("---")).collect();
            let der = base64::engine::general_purpose::STANDARD
                .decode(text)
                .unwrap();
            let key = RsaKeyPair::from_pkcs8(&der).unwrap();
            let base64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
            let head = json!({ "alg": "RS256", "kid": "key-e2e" }).to_string();
            let claims =
                json!({ "iss": "i", "scope": "s", "aud": aud, "iat": iat, "exp": iat + 3600 })
                    .to_string();
            let signed = format!("{}.{}", base64.encode(head), base64.encode(claims));
            let mut signature = vec![0; key.public().modulus_len()];
            key.sign(
                &ring::signature::RSA_PKCS1_SHA256,
                &ring::rand::SystemRandom::new(),
                signed.as_bytes(),
                &mut signature,
            )
            .unwrap();
            format!("{signed}.{}", base64.encode(signature))
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let keys = form(&[("one", &one), ("plain", "x")]);
        let ask = |assertion: &str| {
            let grant = "urn:ietf:params:oauth:grant-type:jwt-bearer";
            read(
                None,
                &form(&[("grant_type", grant), ("assertion", assertion)]),
                &keys,
            )
        };
        let (seen, right) = ask(&sign(&one, GOOGLE_AUDIENCE, now - 10));
        assert!(right && seen.contains("signed-by=one"), "{seen:?}");
        let (seen, right) = ask(&sign(&two, GOOGLE_AUDIENCE, now));
        assert!(!right && seen.contains("signed-by=nobody"), "{seen:?}");
        for (aud, iat) in [("https://x.example", now), (GOOGLE_AUDIENCE, now - 100)] {
            let (seen, right) = ask(&sign(&one, aud, iat));
            assert!(!right && seen.contains("claims=wrong"), "{seen:?}");
        }
        assert!(!ask("a.b.c").1);
    }
}
