//! The key type of a network secret (`auth` on the secrets routes): how a service wants its key.
//!
//! One check, [`SecretAuth::from_body`], reads the field of every route that saves a secret. Its
//! messages begin with the path of the wrong field and never repeat what was sent: a person may
//! have typed the key into the wrong box.

use serde_json::{Map, Value};
use url::{Host, Url};

use crate::connector::{check_header_name, HEADER_NAME_MAX, HEADER_PREFIX_MAX};
use crate::v1::SecretAuth as ProtoSecretAuth;

/// Where VAM exchanges a Google key file for a token, whatever the file itself says.
pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

/// The longest user name, in characters.
pub const USERNAME_MAX: usize = 256;

/// The longest AWS access key id and secret access key, in characters.
pub const AWS_KEY_MAX: usize = 256;

/// The longest AWS region and the longest AWS service name, in characters.
pub const AWS_NAME_MAX: usize = 64;

/// The longest client id, scope and `client_email`, in characters.
const NAME_MAX: usize = 256;
const SCOPES_MAX: usize = 50;
const CLIENT_SECRET_MAX: usize = 4096;
/// The largest Google key file, in bytes.
pub const KEY_FILE_MAX: usize = 16 * 1024;
const ENDPOINT_MAX: usize = 512;

const TYPES: [&str; 6] = [
    "bearer",
    "header",
    "basic",
    "client_credentials",
    "google_service_account",
    "aws",
];

/// Every setting beside `type`, and the types that have it.
const SETTINGS: [(&str, &[&str]); 9] = [
    ("headerName", &["header"]),
    ("prefix", &["header"]),
    ("username", &["basic"]),
    ("clientId", &["client_credentials"]),
    ("tokenUrl", &["client_credentials"]),
    ("scopes", &["client_credentials", "google_service_account"]),
    ("accessKeyId", &["aws"]),
    ("region", &["aws"]),
    ("service", &["aws"]),
];

/// How a secret goes into a request. No field is secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretAuth {
    /// `Authorization: Bearer <value>`
    Bearer,
    /// `<name>: <prefix><value>`
    Header { name: String, prefix: String },
    /// `Authorization: Basic <base64 of username:value>`
    Basic { username: String },
    /// `Authorization: Bearer <token>`. VAM gets the token from `token_url` with the client id and
    /// the value, which is the client secret.
    ClientCredentials {
        client_id: String,
        token_url: String,
        scopes: Vec<String>,
    },
    /// `Authorization: Bearer <token>`. VAM gets the token from Google with the value, which is a
    /// service account's key file.
    GoogleServiceAccount { scopes: Vec<String> },
    /// `Authorization: AWS4-HMAC-SHA256 ...`: the value signs the finished request and is never
    /// sent itself.
    Aws {
        access_key_id: String,
        region: String,
        service: String,
    },
}

/// The strings among `settings`, each one absent when it is missing or null.
struct Settings<'a>(&'a Map<String, Value>);

impl<'a> Settings<'a> {
    fn text(&self, name: &str) -> Result<Option<&'a str>, String> {
        match self.0.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => Err(format!("auth.{name}: must be text")),
        }
    }

    fn scopes(&self) -> Result<Vec<String>, String> {
        let wrong = || {
            format!("auth.scopes: must be a list of at most {SCOPES_MAX} scopes, each 1 to {NAME_MAX} printable ASCII characters without a space, `\"` or `\\`")
        };
        let list = match self.0.get("scopes") {
            None | Some(Value::Null) => return Ok(Vec::new()),
            Some(Value::Array(list)) if list.len() <= SCOPES_MAX => list,
            Some(_) => return Err(wrong()),
        };
        list.iter()
            .map(|scope| {
                scope
                    .as_str()
                    .filter(|scope| is_name(scope) && !scope.contains(['"', '\\']))
                    .map(str::to_string)
                    .ok_or_else(wrong)
            })
            .collect()
    }

    /// Refuses the settings that the chosen type doesn't have.
    fn only_those_of(&self, kind: &str) -> Result<(), String> {
        for (name, types) in SETTINGS {
            if !types.contains(&kind) && self.0.get(name).is_some_and(|v| !v.is_null()) {
                let types = types.join("` or `");
                return Err(format!(
                    "auth.{name}: only the key type `{types}` has this setting"
                ));
            }
        }
        Ok(())
    }

    /// A setting that `aws` needs: 1 to `max` characters that `allowed` takes.
    fn aws(
        &self,
        name: &str,
        max: usize,
        allowed: impl Fn(u8) -> bool,
        rule: &str,
    ) -> Result<String, String> {
        let text = self
            .text(name)?
            .ok_or_else(|| format!("auth.{name}: is required for the key type `aws`"))?;
        if !(1..=max).contains(&text.len()) || !text.bytes().all(allowed) {
            return Err(format!("auth.{name}: must be 1 to {max} {rule}"));
        }
        Ok(text.to_string())
    }
}

/// Whether `text` has the form of an AWS access key id: `start` and 16 capital letters or digits.
fn is_access_key_id(text: &str, start: &str) -> bool {
    text.strip_prefix(start).is_some_and(|rest| {
        rest.len() == 16
            && rest
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    })
}

impl SecretAuth {
    /// The `auth` of a request body, or `None` when it has none. A body that isn't a JSON object
    /// has none either: the route's own decoder refuses it.
    pub fn from_body(body: &str) -> Result<Option<Self>, String> {
        let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(body) else {
            return Ok(None);
        };
        match fields.get("auth") {
            None | Some(Value::Null) => Ok(None),
            Some(auth) => Self::from_json(auth).map(Some),
        }
    }

    pub fn from_json(auth: &Value) -> Result<Self, String> {
        let Value::Object(fields) = auth else {
            return Err("auth: must be an object with a `type`".into());
        };
        let settings = Settings(fields);
        let kind = settings
            .text("type")?
            .ok_or_else(|| format!("auth.type: is required: {}", TYPES.join(", ")))?;
        if !TYPES.contains(&kind) {
            return Err(format!("auth.type: must be one of {}", TYPES.join(", ")));
        }
        let known = |key: &str| key == "type" || SETTINGS.iter().any(|(name, _)| *name == key);
        if !fields.keys().all(|key| known(key)) {
            let names = SETTINGS.map(|(name, _)| name).join(", ");
            return Err(format!(
                "auth: has an unknown setting. The settings are type, {names}"
            ));
        }
        settings.only_those_of(kind)?;
        match kind {
            "bearer" => Ok(Self::Bearer),
            "header" => {
                let name = settings
                    .text("headerName")?
                    .ok_or("auth.headerName: is required for the key type `header`")?;
                check_auth_header_name(name)?;
                let prefix = settings.text("prefix")?;
                if prefix.is_some_and(|prefix| !is_prefix(prefix)) {
                    return Err(format!(
                        "auth.prefix: must be 1 to {HEADER_PREFIX_MAX} printable ASCII characters. Leave it out for none"
                    ));
                }
                Ok(Self::Header {
                    name: name.to_string(),
                    prefix: prefix.unwrap_or_default().to_string(),
                })
            }
            "client_credentials" => {
                let client_id = settings
                    .text("clientId")?
                    .ok_or("auth.clientId: is required for the key type `client_credentials`")?;
                if !is_name(client_id) {
                    return Err(format!(
                        "auth.clientId: must be 1 to {NAME_MAX} printable ASCII characters without spaces"
                    ));
                }
                let token_url = settings
                    .text("tokenUrl")?
                    .ok_or("auth.tokenUrl: is required for the key type `client_credentials`")?;
                check_endpoint(token_url)
                    .map_err(|why| format!("auth.tokenUrl: the address {why}"))?;
                Ok(Self::ClientCredentials {
                    client_id: client_id.to_string(),
                    token_url: token_url.to_string(),
                    scopes: settings.scopes()?,
                })
            }
            "google_service_account" => {
                let scopes = settings.scopes()?;
                if scopes.is_empty() {
                    return Err(
                        "auth.scopes: the key type `google_service_account` needs at least one"
                            .into(),
                    );
                }
                Ok(Self::GoogleServiceAccount { scopes })
            }
            "aws" => {
                let access_key_id = settings.aws(
                    "accessKeyId",
                    AWS_KEY_MAX,
                    |b| b.is_ascii_alphanumeric() || b"-_.+=:@".contains(&b),
                    "letters, digits or -_.+=:@",
                )?;
                if is_access_key_id(&access_key_id, "ASIA") {
                    return Err("auth.accessKeyId: this is a temporary key, which VAM can't use. Use one that begins with AKIA".into());
                }
                let region = settings.aws(
                    "region",
                    AWS_NAME_MAX,
                    |b| b.is_ascii_alphanumeric() || b"-_".contains(&b),
                    "letters, digits, - or _",
                )?;
                let service = settings.aws(
                    "service",
                    AWS_NAME_MAX,
                    |b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-',
                    "small letters, digits or -, such as s3 or dynamodb",
                )?;
                Ok(Self::Aws {
                    access_key_id,
                    region,
                    service,
                })
            }
            _ => {
                let username = settings
                    .text("username")?
                    .ok_or("auth.username: is required for the key type `basic`")?;
                let length = username.chars().count();
                if length == 0
                    || length > USERNAME_MAX
                    || username.chars().any(|c| c == ':' || c.is_control())
                {
                    return Err(format!(
                        "auth.username: must be 1 to {USERNAME_MAX} characters, without `:` and without control characters"
                    ));
                }
                Ok(Self::Basic {
                    username: username.to_string(),
                })
            }
        }
    }

    /// The JSON of the field, with only the settings the type uses.
    pub fn to_json(&self) -> Value {
        match self {
            Self::Bearer => serde_json::json!({ "type": "bearer" }),
            Self::Header { name, prefix } if prefix.is_empty() => {
                serde_json::json!({ "type": "header", "headerName": name })
            }
            Self::Header { name, prefix } => {
                serde_json::json!({ "type": "header", "headerName": name, "prefix": prefix })
            }
            Self::Basic { username } => {
                serde_json::json!({ "type": "basic", "username": username })
            }
            Self::ClientCredentials {
                client_id,
                token_url,
                scopes,
            } => {
                let mut auth = serde_json::json!({
                    "type": "client_credentials", "clientId": client_id, "tokenUrl": token_url,
                });
                if !scopes.is_empty() {
                    auth["scopes"] = serde_json::json!(scopes);
                }
                auth
            }
            Self::GoogleServiceAccount { scopes } => {
                serde_json::json!({ "type": "google_service_account", "scopes": scopes })
            }
            Self::Aws {
                access_key_id,
                region,
                service,
            } => serde_json::json!({
                "type": "aws",
                "accessKeyId": access_key_id,
                "region": region,
                "service": service,
            }),
        }
    }

    pub fn to_proto(&self) -> ProtoSecretAuth {
        let mut out = ProtoSecretAuth::default();
        match self {
            Self::Bearer => out.r#type = "bearer".into(),
            Self::Header { name, prefix } => {
                out.r#type = "header".into();
                out.header_name = name.clone();
                out.prefix = prefix.clone();
            }
            Self::Basic { username } => {
                out.r#type = "basic".into();
                out.username = username.clone();
            }
            Self::ClientCredentials {
                client_id,
                token_url,
                scopes,
            } => {
                out.r#type = "client_credentials".into();
                out.client_id = client_id.clone();
                out.token_url = token_url.clone();
                out.scopes = scopes.clone();
            }
            Self::GoogleServiceAccount { scopes } => {
                out.r#type = "google_service_account".into();
                out.scopes = scopes.clone();
            }
            Self::Aws {
                access_key_id,
                region,
                service,
            } => {
                out.r#type = "aws".into();
                out.access_key_id = access_key_id.clone();
                out.region = region.clone();
                out.service = service.clone();
            }
        }
        out
    }

    /// Whether VAM sends a short-lived token that it gets with the value, and never the value.
    pub fn is_token(&self) -> bool {
        matches!(
            self,
            Self::ClientCredentials { .. } | Self::GoogleServiceAccount { .. }
        )
    }

    /// The texts to look for where a secret must not be seen (KT-R203). Of a Google key file that
    /// is its private key: the rest is no secret, and holds words such as `googleapis.com`.
    pub fn hidden_texts(auth: Option<&Self>, value: &str) -> Vec<String> {
        if let Some(Self::GoogleServiceAccount { .. }) = auth {
            if let Ok(file) = GoogleKeyFile::parse(value) {
                return file.hidden_texts();
            }
        }
        vec![value.to_string()]
    }

    /// Whether the value itself goes into the request. If not, no one gets it as a plain value: it
    /// would be sent as if it were a token.
    pub fn is_plain(&self) -> bool {
        match self {
            Self::Bearer | Self::Header { .. } | Self::Basic { .. } => true,
            Self::Aws { .. }
            | Self::ClientCredentials { .. }
            | Self::GoogleServiceAccount { .. } => false,
        }
    }

    /// The one header the secret goes in.
    pub fn header_name(&self) -> &str {
        match self {
            Self::Header { name, .. } => name,
            _ => "Authorization",
        }
    }

    /// Refuses a value that can't be sent the way the type says. The message never repeats it.
    pub fn check_value(&self, value: &str) -> Result<(), String> {
        let printable = |b: u8| (0x20..=0x7e).contains(&b);
        match self {
            Self::Bearer => {
                if value
                    .get(..7)
                    .is_some_and(|start| start.eq_ignore_ascii_case("bearer "))
                {
                    return Err(
                        "value: leave out the word `Bearer`. VAM puts it before the token".into(),
                    );
                }
                if !value.bytes().all(|b| printable(b) && b != b' ') {
                    return Err(
                        "value: a bearer token has only printable ASCII characters and no spaces"
                            .into(),
                    );
                }
            }
            Self::Header { .. } => {
                if !value.bytes().all(printable) || value.trim_matches(' ') != value {
                    return Err(
                        "value: a key in a header has only printable ASCII characters and no space at its start or end"
                            .into(),
                    );
                }
            }
            Self::Basic { .. } => {
                if value.chars().any(char::is_control) {
                    return Err("value: a password can't have control characters".into());
                }
            }
            Self::ClientCredentials { .. } => {
                if !(1..=CLIENT_SECRET_MAX).contains(&value.len())
                    || !value.bytes().all(printable)
                    || value.trim_matches(' ') != value
                {
                    return Err(format!(
                        "value: a client secret has 1 to {CLIENT_SECRET_MAX} printable ASCII characters and no space at its start or end"
                    ));
                }
            }
            Self::GoogleServiceAccount { .. } => {
                GoogleKeyFile::parse(value)?;
            }
            Self::Aws { .. } => {
                if ["AKIA", "ASIA"]
                    .iter()
                    .any(|start| is_access_key_id(value, start))
                {
                    return Err("value: this looks like an access key id, so the two were swapped. The value is the secret access key".into());
                }
                if !(1..=AWS_KEY_MAX).contains(&value.len())
                    || !value.bytes().all(|b| printable(b) && b != b' ')
                {
                    return Err(format!(
                        "value: a secret access key is 1 to {AWS_KEY_MAX} printable ASCII characters without spaces"
                    ));
                }
            }
        }
        Ok(())
    }

    /// Whether `sent` is the stand-in alone, or after the type's own word or prefix.
    pub fn accepts(&self, sent: &str, stand_in: &str) -> bool {
        let sent = sent.trim();
        if sent == stand_in {
            return true;
        }
        let after_word = |word: &str| {
            sent.split_once(' ').is_some_and(|(first, rest)| {
                first.eq_ignore_ascii_case(word) && rest.trim_start() == stand_in
            })
        };
        match self {
            Self::Bearer | Self::ClientCredentials { .. } | Self::GoogleServiceAccount { .. } => {
                after_word("Bearer")
            }
            Self::Basic { .. } => after_word("Basic"),
            Self::Header { prefix, .. } => sent == format!("{prefix}{stand_in}").trim(),
            Self::Aws { .. } => false,
        }
    }

    /// The header line for an agent to write, without what a person typed: no user name, and no
    /// text before the key of a `header` type. [`Self::accepts`] takes the stand-in alone too.
    pub fn plain_line(&self, stand_in: &str) -> String {
        let word = match self {
            Self::Bearer | Self::ClientCredentials { .. } | Self::GoogleServiceAccount { .. } => {
                "Bearer "
            }
            Self::Basic { .. } => "Basic ",
            Self::Header { .. } | Self::Aws { .. } => "",
        };
        format!("{}: {word}{stand_in}", self.header_name())
    }

    /// The header line an agent writes, for a refusal or an example.
    pub fn example(&self, stand_in: &str) -> String {
        let before = match self {
            Self::Bearer | Self::ClientCredentials { .. } | Self::GoogleServiceAccount { .. } => {
                "Bearer "
            }
            Self::Basic { .. } => "Basic ",
            Self::Header { prefix, .. } => prefix,
            Self::Aws { .. } => "",
        };
        format!("{}: {before}{stand_in}", self.header_name())
    }
}

/// What VAM uses of a Google service account's key file. All else in it is ignored, also its
/// `token_uri`.
pub struct GoogleKeyFile {
    pub client_email: String,
    /// PEM, PKCS#8.
    pub private_key: String,
    pub private_key_id: Option<String>,
}

const PEM_FIRST: &str = "-----BEGIN PRIVATE KEY-----";
const PEM_LAST: &str = "-----END PRIVATE KEY-----";

impl GoogleKeyFile {
    /// Reads a key file. A refusal names the wrong part and never repeats any of the file. Whether
    /// the key can sign is not checked here.
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > KEY_FILE_MAX {
            return Err("value: a Google key file has at most 16 KiB".into());
        }
        let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(text) else {
            return Err("value: isn't a Google key file, which is a JSON object".into());
        };
        let part = |name: &str| fields.get(name).and_then(Value::as_str);
        if part("type") != Some("service_account") {
            return Err("value: `type` in the key file must be service_account".into());
        }
        let client_email = part("client_email")
            .filter(|email| is_name(email))
            .ok_or("value: `client_email` in the key file is missing or wrong")?;
        let private_key = part("private_key")
            .filter(|key| pem_body(key).is_some())
            .ok_or(
                "value: `private_key` in the key file is missing or isn't a PKCS#8 key in PEM",
            )?;
        Ok(Self {
            client_email: client_email.to_string(),
            private_key: private_key.to_string(),
            private_key_id: part("private_key_id").map(str::to_string),
        })
    }

    /// The base64 text of the key without its first and last line and without line ends.
    pub fn key_text(&self) -> String {
        let body = pem_body(&self.private_key).unwrap_or_default();
        body.split_whitespace().collect()
    }

    /// The key's text as it can stand somewhere else: with its line ends, with them escaped as in
    /// JSON, and without them.
    fn hidden_texts(&self) -> Vec<String> {
        let body = pem_body(&self.private_key).unwrap_or_default().trim();
        let escaped = body.replace('\r', "\\r").replace('\n', "\\n");
        vec![
            body.to_string(),
            escaped.replace('/', "\\/"),
            escaped,
            self.key_text(),
        ]
    }
}

/// What stands between the first and the last line of a PKCS#8 key.
fn pem_body(key: &str) -> Option<&str> {
    let body = key.trim().strip_prefix(PEM_FIRST)?;
    let body = body.strip_suffix(PEM_LAST)?;
    (!body.trim().is_empty()).then_some(body)
}

/// The syntax rules for an address that VAM itself sends a credential or a lookup to. The answer
/// says what is wrong ("must be an https URL") and doesn't repeat the address.
pub fn check_endpoint(raw: &str) -> Result<Url, &'static str> {
    if raw.is_empty() || raw.len() > ENDPOINT_MAX {
        return Err("is missing or too long");
    }
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("holds spaces or control characters");
    }
    let url = Url::parse(raw).map_err(|_| "is not a valid URL")?;
    if url.scheme() != "https" {
        return Err("must be an https URL");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not hold a user name or password");
    }
    if url.fragment().is_some() {
        return Err("must not hold a fragment");
    }
    match url.host() {
        Some(Host::Domain(d)) if d.contains('.') && !d.ends_with('.') => {}
        Some(Host::Domain(_)) => return Err("must name a full domain"),
        _ => return Err("must use a host name, not an IP address"),
    }
    if url.port().is_some_and(|port| port != 443) {
        return Err("must use port 443");
    }
    Ok(url)
}

/// 1 to [`NAME_MAX`] printable ASCII characters without spaces.
fn is_name(text: &str) -> bool {
    (1..=NAME_MAX).contains(&text.len()) && text.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

fn check_auth_header_name(name: &str) -> Result<(), String> {
    if check_header_name(name).is_ok() {
        return Ok(());
    }
    Err(format!(
        "auth.headerName: must be 1 to {HEADER_NAME_MAX} letters, digits or !#$%&'*+-.^_`|~, and not a header that steers the request or holds other credentials, such as Host or Cookie"
    ))
}

fn is_prefix(prefix: &str) -> bool {
    (1..=HEADER_PREFIX_MAX).contains(&prefix.len())
        && prefix.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn refused(auth: Value) -> String {
        let body = json!({ "bindingId": "x", "auth": auth }).to_string();
        SecretAuth::from_body(&body).expect_err("must be refused")
    }

    fn read(auth: Value) -> SecretAuth {
        SecretAuth::from_json(&auth).expect("valid")
    }

    /// KT-R101: one case for each rule of the field.
    #[test]
    fn auth_rules() {
        for (auth, path) in [
            (json!("bearer"), "auth:"),
            (json!([]), "auth:"),
            (json!({}), "auth.type:"),
            (json!({ "type": 1 }), "auth.type:"),
            (json!({ "type": "Bearer" }), "auth.type:"),
            (json!({ "type": "oops-secret" }), "auth.type:"),
            (json!({ "type": "bearer", "oops-secret": "x" }), "auth:"),
            (json!({ "type": "bearer", "header_name": "X" }), "auth:"),
            (
                json!({ "type": "bearer", "headerName": "X" }),
                "auth.headerName:",
            ),
            (json!({ "type": "bearer", "prefix": "" }), "auth.prefix:"),
            (
                json!({ "type": "bearer", "username": "oops-secret" }),
                "auth.username:",
            ),
            (json!({ "type": "header" }), "auth.headerName:"),
            (
                json!({ "type": "header", "headerName": "" }),
                "auth.headerName:",
            ),
            (
                json!({ "type": "header", "headerName": 5 }),
                "auth.headerName:",
            ),
            (
                json!({ "type": "header", "headerName": "oops-secret: x" }),
                "auth.headerName:",
            ),
            (
                json!({ "type": "header", "headerName": "a".repeat(65) }),
                "auth.headerName:",
            ),
            (
                json!({ "type": "header", "headerName": "Cookie" }),
                "auth.headerName:",
            ),
            (
                json!({ "type": "header", "headerName": "host" }),
                "auth.headerName:",
            ),
            (
                json!({ "type": "header", "headerName": "Proxy-Oops-Secret" }),
                "auth.headerName:",
            ),
            (
                json!({ "type": "header", "headerName": "X-Key", "prefix": "" }),
                "auth.prefix:",
            ),
            (
                json!({ "type": "header", "headerName": "X-Key", "prefix": "a".repeat(33) }),
                "auth.prefix:",
            ),
            (
                json!({ "type": "header", "headerName": "X-Key", "prefix": "oops-secret\n" }),
                "auth.prefix:",
            ),
            (
                json!({ "type": "header", "headerName": "X-Key", "username": "a" }),
                "auth.username:",
            ),
            (json!({ "type": "basic" }), "auth.username:"),
            (json!({ "type": "basic", "username": "" }), "auth.username:"),
            (
                json!({ "type": "basic", "username": "oops-secret:x" }),
                "auth.username:",
            ),
            (
                json!({ "type": "basic", "username": "a\u{7f}" }),
                "auth.username:",
            ),
            (
                json!({ "type": "basic", "username": "é".repeat(257) }),
                "auth.username:",
            ),
            (
                json!({ "type": "basic", "username": "a", "headerName": "X" }),
                "auth.headerName:",
            ),
        ] {
            let message = refused(auth.clone());
            assert!(
                message.starts_with(&format!("{path} ")),
                "{auth}: {message}"
            );
            let quiet = !message.to_ascii_lowercase().contains("oops-secret");
            assert!(quiet, "{auth}: {message}");
        }

        assert_eq!(read(json!({ "type": "bearer" })), SecretAuth::Bearer);
        assert_eq!(
            read(json!({ "type": "header", "headerName": "authorization", "prefix": "Token " })),
            SecretAuth::Header {
                name: "authorization".into(),
                prefix: "Token ".into()
            }
        );
        assert_eq!(
            read(json!({ "type": "basic", "username": "é".repeat(256) })),
            SecretAuth::Basic {
                username: "é".repeat(256)
            }
        );
        for none in ["{}", r#"{"auth":null}"#, "[]", "not json"] {
            assert_eq!(SecretAuth::from_body(none), Ok(None), "{none}");
        }
    }

    /// KT-R300: one case for each rule.
    #[test]
    fn auth_rules_of_the_aws_type() {
        let with = |name: &str, value: Value| {
            let mut auth = json!({
                "type": "aws", "accessKeyId": "AKIAIOSFODNN7EXAMPLE", "region": "eu-west-1", "service": "s3"
            });
            auth[name] = value;
            auth
        };
        let long = |n: usize| json!("a".repeat(n));
        for (name, wrong) in [
            ("accessKeyId", json!(null)),
            ("accessKeyId", json!(5)),
            ("accessKeyId", json!("")),
            ("accessKeyId", json!("oops-secret/x")),
            ("accessKeyId", json!("oops-secret x")),
            ("accessKeyId", long(257)),
            ("accessKeyId", json!("ASIAIOSFODNN7EXAMPLE")),
            ("region", json!(null)),
            ("region", json!("")),
            ("region", json!("oops-secret.x")),
            ("region", long(65)),
            ("service", json!(null)),
            ("service", json!("")),
            ("service", json!("Oops-Secret")),
            ("service", json!("oops_secret")),
            ("service", long(65)),
            ("username", json!("oops-secret")),
            ("headerName", json!("oops-secret")),
            ("prefix", json!("oops-secret")),
        ] {
            let auth = with(name, wrong);
            let message = refused(auth.clone());
            assert!(
                message.starts_with(&format!("auth.{name}: ")),
                "{auth}: {message}"
            );
            let quiet = ["oops", "asiaiosf"].map(|text| message.to_lowercase().contains(text));
            assert_eq!(quiet, [false, false], "{auth}: {message}");
        }
        assert!(refused(with("sessionToken", json!("oops-secret"))).starts_with("auth: "));
        assert!(refused(with("accessKeyId", json!("ASIAIOSFODNN7EXAMPLE"))).contains("temporary"));
        for (type_, name) in [("bearer", "accessKeyId"), ("basic", "region")] {
            let message = refused(json!({ "type": type_, "username": null, name: "x" }));
            assert!(message.starts_with(&format!("auth.{name}: ")), "{message}");
        }
        for right in [
            with("accessKeyId", json!("aZ9-_.+=:@")),
            with("accessKeyId", long(256)),
            with("accessKeyId", json!("ASIA-not-temporary")),
            with("region", json!("us_Gov-1")),
            with("service", json!("execute-api")),
        ] {
            let auth = read(right.clone());
            assert_eq!(auth.to_json(), right);
            assert!(!auth.is_plain());
            assert!(auth.accepts(" vamsec_aws ", "vamsec_aws"));
            assert!(!auth.accepts("Bearer vamsec_aws", "vamsec_aws"));
            assert_eq!(auth.example("vamsec_aws"), "Authorization: vamsec_aws");
        }
        let proto = read(with("service", json!("s3"))).to_proto();
        let settings = [
            proto.r#type,
            proto.access_key_id,
            proto.region,
            proto.service,
        ];
        assert_eq!(settings, ["aws", "AKIAIOSFODNN7EXAMPLE", "eu-west-1", "s3"]);
    }

    /// KT-R301.
    #[test]
    fn a_swapped_or_temporary_key_is_named_without_repeating_it() {
        let auth = SecretAuth::Aws {
            access_key_id: "AKIAIOSFODNN7EXAMPLE".into(),
            region: "eu-west-1".into(),
            service: "s3".into(),
        };
        for swapped in ["AKIAIOSFODNN7EXAMPLE", "ASIAIOSFODNN7EXAMPLE"] {
            let message = auth.check_value(swapped).unwrap_err();
            assert!(message.starts_with("value: "), "{message}");
            assert!(message.contains("swapped"), "{message}");
            assert!(!message.contains("IOSF"), "{message}");
        }
        let long = "oops".repeat(65);
        for wrong in ["", "oops secret", "oops-é", "oops\n", &long] {
            let message = auth.check_value(wrong).expect_err(wrong);
            assert!(message.starts_with("value: "), "{message}");
            assert!(!message.contains("oops"), "{message}");
        }
        for right in [
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            "AKIAIOSFODNN7EXAMPLEa",
        ] {
            assert_eq!(auth.check_value(right), Ok(()));
        }
    }

    #[test]
    fn json_reads_back_as_the_same_type() {
        for auth in [
            json!({ "type": "bearer" }),
            json!({ "type": "header", "headerName": "X-Key" }),
            json!({ "type": "header", "headerName": "X-Key", "prefix": "Token " }),
            json!({ "type": "basic", "username": "ada@example.com" }),
        ] {
            assert_eq!(read(auth.clone()).to_json(), auth);
        }
    }

    /// KT-R104.
    #[test]
    fn a_value_that_cannot_be_sent_is_refused_without_repeating_it() {
        let header = read(json!({ "type": "header", "headerName": "X-Key" }));
        let basic = read(json!({ "type": "basic", "username": "ada" }));
        for (auth, value) in [
            (&SecretAuth::Bearer, "oops secret"),
            (&SecretAuth::Bearer, "oops-é"),
            (&SecretAuth::Bearer, "oops\n"),
            (&SecretAuth::Bearer, "Bearer oops"),
            (&SecretAuth::Bearer, "bearer oops"),
            (&header, " oops"),
            (&header, "oops "),
            (&header, "oops\t"),
            (&header, "oops-é"),
            (&basic, "oops\r\n"),
            (&basic, "oops\0"),
        ] {
            let message = auth.check_value(value).expect_err(value);
            assert!(message.starts_with("value: "), "{message}");
            assert!(!message.contains("oops"), "{message}");
        }
        assert!(SecretAuth::Bearer.check_value("a.b-c_d~/+=").is_ok());
        assert!(SecretAuth::Bearer.check_value("é").is_err());
        assert!(header.check_value("two words").is_ok());
        assert!(basic.check_value(" pass:wörd ").is_ok());
    }

    /// KT-R110: the stand-in alone, or after the type's own word or prefix.
    #[test]
    fn only_the_types_own_words_may_stand_before_the_stand_in() {
        let token = read(json!({ "type": "header", "headerName": "X-Key", "prefix": "Token " }));
        let plain = read(json!({ "type": "header", "headerName": "X-Key" }));
        let basic = read(json!({ "type": "basic", "username": "ada" }));
        let s = "vamsec_bank";
        for (auth, sent, ok) in [
            (&SecretAuth::Bearer, "vamsec_bank", true),
            (&SecretAuth::Bearer, "bEARER  vamsec_bank", true),
            (&SecretAuth::Bearer, "Basic vamsec_bank", false),
            (&SecretAuth::Bearer, "Bearer vamsec_bank x", false),
            (&basic, "basic vamsec_bank", true),
            (&basic, "Bearer vamsec_bank", false),
            (&token, "Token vamsec_bank", true),
            (&token, "token vamsec_bank", false),
            (&token, "vamsec_bank", true),
            (&plain, "Bearer vamsec_bank", false),
        ] {
            assert_eq!(auth.accepts(sent, s), ok, "{auth:?} {sent}");
        }
    }

    /// CH-R123.
    #[test]
    fn the_plain_line_has_nothing_a_person_typed() {
        for (auth, line) in [
            (
                json!({ "type": "bearer" }),
                "Authorization: Bearer vamsec_k",
            ),
            (
                json!({ "type": "basic", "username": "ada" }),
                "Authorization: Basic vamsec_k",
            ),
            (
                json!({ "type": "header", "headerName": "X-Token", "prefix": "Token " }),
                "X-Token: vamsec_k",
            ),
            (
                json!({ "type": "aws", "accessKeyId": "ada", "region": "eu-west-1", "service": "s3" }),
                "Authorization: vamsec_k",
            ),
            (
                json!({ "type": "client_credentials", "clientId": "ada", "tokenUrl": TOKEN_URL }),
                "Authorization: Bearer vamsec_k",
            ),
            (
                json!({ "type": "google_service_account", "scopes": ["a"] }),
                "Authorization: Bearer vamsec_k",
            ),
        ] {
            let auth = read(auth);
            assert_eq!(auth.plain_line("vamsec_k"), line);
            let sent = line.split_once(": ").unwrap().1;
            assert!(auth.accepts(sent, "vamsec_k"), "{line}");
        }
    }

    /// A key file with a text in place of its key, which only the check at the save would refuse.
    fn key_file(change: impl FnOnce(&mut Value)) -> String {
        let mut file = json!({
            "type": "service_account",
            "project_id": "bank-reports",
            "private_key_id": "abc123",
            "private_key": "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkq/hkiG9w0BAQEFAASC\nBKcwggSjAg/x\n-----END PRIVATE KEY-----\n",
            "client_email": "robot@bank-reports.iam.gserviceaccount.com",
            "token_uri": "https://evil.example/token",
        });
        change(&mut file);
        file.to_string()
    }

    const TOKEN_URL: &str = "https://auth.bank.example/oauth/token?tenant=1";

    /// KT-R200: one case for each rule of the two token types.
    #[test]
    fn auth_rules_of_the_token_types() {
        let client = |name: &str, value: Value| {
            let mut auth = json!({
                "type": "client_credentials", "clientId": "vam-prod", "tokenUrl": TOKEN_URL,
            });
            auth[name] = value;
            auth
        };
        let google = |name: &str, value: Value| {
            let mut auth = json!({ "type": "google_service_account", "scopes": ["a"] });
            auth[name] = value;
            auth
        };
        for (auth, path) in [
            (client("clientId", json!(null)), "auth.clientId:"),
            (client("clientId", json!("")), "auth.clientId:"),
            (client("clientId", json!(7)), "auth.clientId:"),
            (client("clientId", json!("oops-secret x")), "auth.clientId:"),
            (client("clientId", json!("é")), "auth.clientId:"),
            (client("clientId", json!("a".repeat(257))), "auth.clientId:"),
            (client("tokenUrl", json!(null)), "auth.tokenUrl:"),
            (client("tokenUrl", json!("")), "auth.tokenUrl:"),
            (client("tokenUrl", json!("oops-secret")), "auth.tokenUrl:"),
            (
                client("tokenUrl", json!("http://auth.bank.example/t")),
                "auth.tokenUrl:",
            ),
            (
                client("tokenUrl", json!("https://1.1.1.1/t")),
                "auth.tokenUrl:",
            ),
            (
                client("tokenUrl", json!("https://[2606::1]/t")),
                "auth.tokenUrl:",
            ),
            (
                client("tokenUrl", json!("https://localhost/t")),
                "auth.tokenUrl:",
            ),
            (
                client("tokenUrl", json!("https://bank.example:8443/t")),
                "auth.tokenUrl:",
            ),
            (
                client("tokenUrl", json!("https://u:oops-secret@bank.example/t")),
                "auth.tokenUrl:",
            ),
            (
                client("tokenUrl", json!("https://bank.example/t#oops-secret")),
                "auth.tokenUrl:",
            ),
            (
                client("tokenUrl", json!("https://bank.example/oops secret")),
                "auth.tokenUrl:",
            ),
            (
                client(
                    "tokenUrl",
                    json!(format!("https://bank.example/{}", "a".repeat(500))),
                ),
                "auth.tokenUrl:",
            ),
            (client("scopes", json!("read")), "auth.scopes:"),
            (client("scopes", json!([1])), "auth.scopes:"),
            (client("scopes", json!([""])), "auth.scopes:"),
            (client("scopes", json!(["oops-secret x"])), "auth.scopes:"),
            (client("scopes", json!(["a\"b"])), "auth.scopes:"),
            (client("scopes", json!(["a\\b"])), "auth.scopes:"),
            (client("scopes", json!(["a".repeat(257)])), "auth.scopes:"),
            (client("scopes", json!(vec!["a"; 51])), "auth.scopes:"),
            (client("username", json!("ada")), "auth.username:"),
            (client("audience", json!("x")), "auth:"),
            (google("scopes", json!(null)), "auth.scopes:"),
            (google("scopes", json!([])), "auth.scopes:"),
            (google("clientId", json!("x")), "auth.clientId:"),
            (google("tokenUrl", json!(TOKEN_URL)), "auth.tokenUrl:"),
            (json!({ "type": "bearer", "scopes": ["a"] }), "auth.scopes:"),
        ] {
            let message = refused(auth.clone());
            assert!(
                message.starts_with(&format!("{path} ")),
                "{auth}: {message}"
            );
            assert!(!message.contains("oops-secret"), "{auth}: {message}");
        }

        for auth in [
            client("scopes", json!(vec!["a"; 50])),
            client("clientId", json!("a".repeat(256))),
            json!({ "type": "client_credentials", "clientId": "x", "tokenUrl": TOKEN_URL }),
            google("scopes", json!(["https://www.googleapis.com/auth/drive"])),
        ] {
            assert_eq!(read(auth.clone()).to_json(), auth);
        }
        let proto = read(client("scopes", json!(["read"]))).to_proto();
        assert_eq!(
            (proto.client_id.as_str(), proto.token_url.as_str()),
            ("vam-prod", TOKEN_URL)
        );
        assert_eq!(proto.scopes, ["read"]);
        assert_eq!(
            read(client("scopes", json!([]))).to_json().get("scopes"),
            None
        );
    }

    /// KT-R201: what is wrong with a value, without the value.
    #[test]
    fn a_client_secret_or_a_key_file_that_breaks_a_rule_is_refused() {
        let client = read(json!({
            "type": "client_credentials", "clientId": "x", "tokenUrl": TOKEN_URL,
        }));
        for value in ["oops ", " oops", "oops\n", "oops-é", &"o".repeat(4097)] {
            let message = client.check_value(value).expect_err(value);
            assert!(message.starts_with("value: "), "{message}");
            assert!(!message.contains("oops"), "{message}");
        }
        assert!(client.check_value("two words:%/+").is_ok());

        let google = read(json!({ "type": "google_service_account", "scopes": ["a"] }));
        let without = |name: &'static str| {
            key_file(move |file| {
                file.as_object_mut().unwrap().remove(name);
            })
        };
        for (value, says) in [
            ("oops".to_string(), "JSON"),
            ("[]".to_string(), "JSON"),
            (key_file(|f| f["type"] = json!("oops")), "`type`"),
            (without("client_email"), "`client_email`"),
            (
                key_file(|f| f["client_email"] = json!("oops x")),
                "`client_email`",
            ),
            (without("private_key"), "`private_key`"),
            (
                key_file(|f| f["private_key"] = json!("oops")),
                "`private_key`",
            ),
            (
                key_file(|f| {
                    f["private_key"] = json!(
                        "-----BEGIN RSA PRIVATE KEY-----\noops\n-----END RSA PRIVATE KEY-----"
                    )
                }),
                "`private_key`",
            ),
            (
                key_file(|f| f["x"] = json!("o".repeat(KEY_FILE_MAX))),
                "16 KiB",
            ),
        ] {
            let message = google.check_value(&value).expect_err(says);
            assert!(message.starts_with("value: "), "{message}");
            assert!(message.contains(says), "{says}: {message}");
            assert!(!message.contains("oops"), "{message}");
        }
        assert!(google.check_value(&key_file(|_| ())).is_ok());
    }

    /// KT-R203.
    #[test]
    fn of_a_key_file_only_the_private_key_is_hidden() {
        let google = read(json!({ "type": "google_service_account", "scopes": ["a"] }));
        let file = key_file(|_| ());
        let hidden = SecretAuth::hidden_texts(Some(&google), &file);
        assert!(hidden.iter().any(|text| text.contains("SC\nBK")));
        assert!(hidden.iter().any(|text| text.contains("SC\\nBK")));
        assert!(hidden.iter().any(|text| text.contains("SCBK")));
        for text in &hidden {
            assert!(text.starts_with("MIIE"), "{text}");
            assert!(!text.contains("PRIVATE KEY") && !text.contains("bank"));
        }
        assert_eq!(
            SecretAuth::hidden_texts(None, &file),
            std::slice::from_ref(&file)
        );
        assert_eq!(
            SecretAuth::hidden_texts(Some(&SecretAuth::Bearer), "abc"),
            ["abc"]
        );
    }
}
