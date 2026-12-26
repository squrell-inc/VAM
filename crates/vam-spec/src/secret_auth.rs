//! The key type of a network secret (`auth` on the secrets routes): how a service wants its key.
//!
//! One check, [`SecretAuth::from_body`], reads the field of every route that saves a secret. Its
//! messages begin with the path of the wrong field and never repeat what was sent: a person may
//! have typed the key into the wrong box.

use serde_json::{Map, Value};

use crate::connector::{check_header_name, HEADER_NAME_MAX, HEADER_PREFIX_MAX};
use crate::v1::SecretAuth as ProtoSecretAuth;

/// The longest user name, in characters.
pub const USERNAME_MAX: usize = 256;

/// Key types that a later version adds. Their refusal says so.
const LATER_TYPES: [&str; 3] = ["client_credentials", "google_service_account", "aws"];

/// How a secret goes into a request. No field is secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretAuth {
    /// `Authorization: Bearer <value>`
    Bearer,
    /// `<name>: <prefix><value>`
    Header { name: String, prefix: String },
    /// `Authorization: Basic <base64 of username:value>`
    Basic { username: String },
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

    /// Refuses the settings that the chosen type doesn't have.
    fn only(&self, allowed: &[&str]) -> Result<(), String> {
        for (name, belongs_to) in [
            ("headerName", "header"),
            ("prefix", "header"),
            ("username", "basic"),
        ] {
            if !allowed.contains(&name) && self.0.get(name).is_some_and(|v| !v.is_null()) {
                return Err(format!(
                    "auth.{name}: only the key type `{belongs_to}` has this setting"
                ));
            }
        }
        Ok(())
    }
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
            .ok_or("auth.type: is required: bearer, header or basic")?;
        if LATER_TYPES.contains(&kind) {
            return Err("auth.type: this version of VAM doesn't have this key type yet".into());
        }
        if !matches!(kind, "bearer" | "header" | "basic") {
            return Err("auth.type: must be bearer, header or basic".into());
        }
        if fields
            .keys()
            .any(|key| !matches!(key.as_str(), "type" | "headerName" | "prefix" | "username"))
        {
            return Err(
                "auth: has an unknown setting. The settings are type, headerName, prefix and username"
                    .into(),
            );
        }
        match kind {
            "bearer" => {
                settings.only(&[])?;
                Ok(Self::Bearer)
            }
            "header" => {
                settings.only(&["headerName", "prefix"])?;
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
            _ => {
                settings.only(&["username"])?;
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
        }
        out
    }

    /// The one header the secret goes in.
    pub fn header_name(&self) -> &str {
        match self {
            Self::Header { name, .. } => name,
            Self::Bearer | Self::Basic { .. } => "Authorization",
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
            Self::Bearer => after_word("Bearer"),
            Self::Basic { .. } => after_word("Basic"),
            Self::Header { prefix, .. } => sent == format!("{prefix}{stand_in}").trim(),
        }
    }

    /// The header line for an agent to write, without what a person typed: no user name, and no
    /// text before the key of a `header` type. [`Self::accepts`] takes the stand-in alone too.
    pub fn plain_line(&self, stand_in: &str) -> String {
        let word = match self {
            Self::Bearer => "Bearer ",
            Self::Basic { .. } => "Basic ",
            Self::Header { .. } => "",
        };
        format!("{}: {word}{stand_in}", self.header_name())
    }

    /// The header line an agent writes, for a refusal or an example.
    pub fn example(&self, stand_in: &str) -> String {
        let before = match self {
            Self::Bearer => "Bearer ",
            Self::Basic { .. } => "Basic ",
            Self::Header { prefix, .. } => prefix,
        };
        format!("{}: {before}{stand_in}", self.header_name())
    }
}

/// The rules of a connector's header name, except that `Authorization` is allowed.
fn check_auth_header_name(name: &str) -> Result<(), String> {
    if name.eq_ignore_ascii_case("authorization") || check_header_name(name).is_ok() {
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
        for later in LATER_TYPES {
            let message = refused(json!({ "type": later, "clientId": "x" }));
            assert!(message.starts_with("auth.type: this version"), "{message}");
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
        ] {
            let auth = read(auth);
            assert_eq!(auth.plain_line("vamsec_k"), line);
            let sent = line.split_once(": ").unwrap().1;
            assert!(auth.accepts(sent, "vamsec_k"), "{line}");
        }
    }
}
