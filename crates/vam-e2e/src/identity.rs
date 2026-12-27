//! The steps that act as a user with a password: `login`, `change-password`,
//! `identity-request`, `create-user`, `put-draft` and `set-role`. An `org` piece keeps its
//! username, user id and generated password in memory (`Account`); nothing here prints, logs or briefs a password or a token.
//!
//! This module is a child of `engine`, so it reads the engine's private state; the shared
//! runner files only register the steps.

use super::{conn, secret_hex, Engine, Fail, Secret};
use crate::scenario::Class;
use crate::world::PieceKind;
use serde::Deserialize;
use serde_json::json;

// ---- step shapes -----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LoginPassword {
    /// The identity's current password.
    #[default]
    Current,
    /// The password it had before its last successful change.
    Previous,
}

/// The letter case the login name is sent in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LoginCase {
    /// The name the user was created under.
    #[default]
    AsCreated,
    Lower,
    Upper,
}

impl LoginCase {
    fn apply(self, name: &str) -> String {
        match self {
            LoginCase::AsCreated => name.to_string(),
            LoginCase::Lower => name.to_ascii_lowercase(),
            LoginCase::Upper => name.to_ascii_uppercase(),
        }
    }
}

/// `login: { as, password, case, refused }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    #[serde(rename = "as")]
    pub as_: String,
    #[serde(default)]
    pub password: LoginPassword,
    /// The case of the login name sent: as created (default), lower or upper.
    #[serde(default)]
    pub case: LoginCase,
    /// `true`: the login must be refused (401) and nothing is stored.
    #[serde(default)]
    pub refused: bool,
    /// Dotted paths into the login answer, matched as in other `fields` (exact, `contains`,
    /// `matches`, `present`, `absent`). The token and refresh token never show in a failure.
    #[serde(default)]
    pub fields: Option<std::collections::BTreeMap<String, serde_yaml::Value>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChangeVia {
    /// The identity's current login session token.
    #[default]
    Session,
    /// The identity's API key (the bootstrap key when `as` is omitted).
    Key,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CurrentForm {
    #[default]
    Right,
    Wrong,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NewForm {
    #[default]
    Fresh,
    Same,
}

fn yes() -> bool {
    true
}

/// `change-password: { as, via, current, new, idempotencyKey, status, contains }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangePassword {
    /// The identity; omitted means the bootstrap key (only meaningful with `via: key`).
    #[serde(rename = "as")]
    pub as_: Option<String>,
    #[serde(default)]
    pub via: ChangeVia,
    #[serde(default)]
    pub current: CurrentForm,
    #[serde(default)]
    pub new: NewForm,
    /// `false` omits the `Idempotency-Key` header.
    #[serde(default = "yes", rename = "idempotencyKey")]
    pub idempotency_key: bool,
    /// The exact status vamd must answer.
    pub status: u16,
    /// A substring the response body must contain.
    pub contains: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Credential {
    Session,
    PreviousSession,
    Key,
    /// The App key of an `app` piece (`as` names the app alias, not an org piece).
    AppKey,
}

/// What an `app` piece made: the App, its owner's key and the one App key it minted.
#[derive(Debug, Clone)]
pub(super) struct AppRec {
    /// The App key's id, for revoking it at cleanup.
    pub(super) key_id: String,
    /// The owner's key (`None`: the bootstrap key), which revokes the App key.
    pub(super) owner_key: Option<String>,
    pub(super) secret: Secret,
}

/// `identity-request: { as, credential, method, path, status, contains, lacks, fields }`
///
/// `path` and the string values of `fields` may hold `{<alias>.userId}`, `{<alias>.username}`
/// and `{<alias>.USERNAME}` (the login name upper-cased) of any `org` identity in `given`; in
/// `path` the value is percent-encoded.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentityRequest {
    #[serde(rename = "as")]
    pub as_: String,
    pub credential: Credential,
    #[serde(default = "get")]
    pub method: String,
    pub path: String,
    /// The exact status vamd must answer.
    pub status: u16,
    /// A substring the response body must contain (judged after the status).
    pub contains: Option<String>,
    /// A substring the response body must not contain (judged after the status).
    pub lacks: Option<String>,
    /// Dotted paths into the JSON body, matched as in other `fields` (exact, `contains`,
    /// `matches`, `present`, `absent`).
    pub fields: Option<std::collections::BTreeMap<String, serde_yaml::Value>>,
    /// The JSON request body (YAML mapped to JSON, placeholders expanded in every string). Without
    /// it a POST sends `{}` and other methods send no body.
    pub body: Option<serde_yaml::Value>,
    /// Keeps a field of the JSON answer (dotted path) as `{{<as>}}` for later paths and bodies.
    pub remember: Option<RememberField>,
    /// Request headers to send, by name: `{ If-None-Match: "{{tag}}" }` (placeholders and
    /// `{{remembered}}` words expanded). Not the credential or `Idempotency-Key`.
    #[serde(default, rename = "requestHeaders")]
    pub request_headers: Option<std::collections::BTreeMap<String, String>>,
    /// A fixed `Idempotency-Key` on a write: the runner sends `e2e-<runTag>-<scenario>-<string>`
    /// (unique per run on a shared node, the same everywhere in one scenario), so a second step
    /// with the same string is a retry. Without it each write gets a fresh key.
    /// `idempotencyKey: false` sends no `Idempotency-Key` header at all (a write refused for the
    /// missing key).
    #[serde(default, rename = "idempotencyKey")]
    pub idempotency_key: Option<IdempotencyKey>,
    /// A file under `e2e/world/fixtures` sent as the raw request body (not JSON).
    #[serde(default, rename = "bodyFile")]
    pub body_file: Option<String>,
    /// The `Content-Type` of a raw body (`bodyFile` or `padTo`).
    #[serde(default, rename = "contentType")]
    pub content_type: Option<String>,
    /// Pads the raw body with zero bytes up to this length (a body over a limit with no large
    /// file in the repo). Needs `bodyFile`.
    #[serde(default, rename = "padTo")]
    pub pad_to: Option<u64>,
    /// Response headers to match, by lower-case name: a string (exact), `{ present: bool }` or
    /// `{ matches: <regex> }`.
    #[serde(default)]
    pub headers: Option<std::collections::BTreeMap<String, serde_yaml::Value>>,
    /// The sha256 (hex) of the answer's bytes: a digest or a `{{remembered}}` word.
    #[serde(default, rename = "bodySha256")]
    pub body_sha256: Option<String>,
}

impl IdentityRequest {
    /// The step reads or sends raw bytes (a raw body, header matchers or a body digest).
    pub fn is_raw(&self) -> bool {
        self.body_file.is_some()
            || self.request_headers.is_some()
            || self.remember.as_ref().is_some_and(|r| r.header.is_some())
            || self.pad_to.is_some()
            || self.headers.is_some()
            || self.body_sha256.is_some()
    }
}

/// One line per header matcher the answer's `headers` do not satisfy.
pub(super) fn header_problems(
    headers: &[(String, String)],
    want: &std::collections::BTreeMap<String, serde_yaml::Value>,
) -> Vec<String> {
    let mut bad = Vec::new();
    for (name, m) in want {
        let got = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str());
        let ok = match m {
            serde_yaml::Value::String(s) => got == Some(s.as_str()),
            serde_yaml::Value::Mapping(map) => {
                if let Some(p) = map.get("present").and_then(|v| v.as_bool()) {
                    got.is_some() == p
                } else if let Some(re) = map.get("matches").and_then(|v| v.as_str()) {
                    match (got, regex::Regex::new(re)) {
                        (Some(g), Ok(re)) => re.is_match(g),
                        _ => false,
                    }
                } else {
                    false
                }
            }
            _ => false,
        };
        if !ok {
            bad.push(format!(
                "header {name}: {} (want {})",
                got.unwrap_or("absent"),
                serde_yaml::to_string(m).unwrap_or_default().trim()
            ));
        }
    }
    bad
}

/// `idempotencyKey` of `identity-request`: a fixed string, or `false` to omit the header.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum IdempotencyKey {
    Omit(bool),
    Fixed(String),
}

/// `remember: { field | header, as }` of `identity-request`: a dotted field of the JSON answer,
/// or a response header by lower-case name (`header` makes the step raw).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RememberField {
    #[serde(default)]
    pub field: Option<String>,
    #[serde(default)]
    pub header: Option<String>,
    #[serde(rename = "as")]
    pub as_: String,
}

/// `put-draft: { piece, as, status, contains }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutDraft {
    /// Alias of a `playbook` or `agent` world piece in `given` (usually `deferred`).
    pub piece: String,
    /// The identity that writes it; omitted means the bootstrap key.
    #[serde(rename = "as")]
    pub as_: Option<String>,
    /// The exact status vamd must answer.
    pub status: u16,
    /// A substring the response body must contain.
    pub contains: Option<String>,
    /// Alias of an `org` piece: the body's URN is the one an earlier `put-draft` of this piece as
    /// that identity wrote, so this identity aims at another's agent.
    #[serde(rename = "urnOf")]
    pub urn_of: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RoleChange {
    /// `POST /v1/users/{id}/publish-grant`.
    Publisher,
    /// `DELETE /v1/users/{id}/publish-grant`.
    Member,
}

/// `set-role: { as, role }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetRole {
    #[serde(rename = "as")]
    pub as_: String,
    pub role: RoleChange,
}

/// `create-user: { as, username, userId, status, contains }`: `POST /v1/users` with a fresh
/// password the runner keeps to itself. `as` omitted is the bootstrap key. `username` may hold
/// `{tag}` (a token unique to the scenario and run) and the placeholders of `identity-request`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateUser {
    #[serde(rename = "as")]
    pub as_: Option<String>,
    pub username: String,
    /// Sent as `userId` when given (a client-chosen id; the node refuses it).
    #[serde(rename = "userId")]
    pub user_id: Option<String>,
    /// The exact status vamd must answer.
    pub status: u16,
    /// A substring the response body must contain.
    pub contains: Option<String>,
}

/// A short token (eight lowercase hex digits) that is the same for the same parts and differs
/// between runs, scenarios and aliases: the parts carry the run tag.
pub(super) fn unique_token(parts: &[&str]) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut h);
    format!("{:08x}", h.finish() as u32)
}

/// The words a `{<alias>.<word>}` placeholder can use.
pub const PLACEHOLDER_FIELDS: [&str; 3] = ["userId", "username", "USERNAME"];

/// Every `{<alias>.<word>}` in `text`: `(alias, word)`. `alias` is letters, digits, `_` and `-`;
/// `word` is letters. Text such as `{{name}}` or `{contains}` is not one.
pub fn placeholders(text: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        rest = &rest[open + 1..];
        let Some(close) = rest.find('}') else { break };
        let inner = &rest[..close];
        if let Some((alias, word)) = inner.split_once('.') {
            let alias_ok = !alias.is_empty()
                && alias
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            let word_ok = !word.is_empty() && word.chars().all(|c| c.is_ascii_alphabetic());
            if alias_ok && word_ok {
                out.push((alias, word));
            }
        }
    }
    out
}

/// Every placeholder (`alias.word`) in the string values of a `fields` map.
pub fn field_placeholders(
    fields: &std::collections::BTreeMap<String, serde_yaml::Value>,
) -> Vec<String> {
    fn walk(v: &serde_yaml::Value, out: &mut Vec<String>) {
        match v {
            serde_yaml::Value::String(s) => {
                out.extend(placeholders(s).into_iter().map(|(a, w)| format!("{a}.{w}")))
            }
            serde_yaml::Value::Mapping(m) => m.values().for_each(|v| walk(v, out)),
            serde_yaml::Value::Sequence(q) => q.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    fields.values().for_each(|v| walk(v, &mut out));
    out
}

/// Every text of a `fields` map that may hold placeholders: the keys and the string values.
pub fn fields_texts(fields: &std::collections::BTreeMap<String, serde_yaml::Value>) -> Vec<String> {
    fn walk(v: &serde_yaml::Value, out: &mut Vec<String>) {
        match v {
            serde_yaml::Value::String(s) => out.push(s.clone()),
            serde_yaml::Value::Mapping(m) => m.values().for_each(|v| walk(v, out)),
            serde_yaml::Value::Sequence(q) => q.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out: Vec<String> = fields.keys().cloned().collect();
    fields.values().for_each(|v| walk(v, &mut out));
    out
}

/// One line per field of `fields` the login `answer` does not satisfy, with the session token
/// and refresh token (and any `hidden` text) scrubbed.
pub(super) fn login_field_problems(
    answer: &serde_json::Value,
    fields: &std::collections::BTreeMap<String, serde_yaml::Value>,
    hidden: &[&str],
) -> Vec<String> {
    let mut secrets: Vec<&str> = hidden.to_vec();
    for k in ["token", "refreshToken"] {
        if let Some(t) = answer[k].as_str() {
            secrets.push(t);
        }
    }
    super::field_problems(answer, fields)
        .iter()
        .map(|l| scrub(l, &secrets))
        .collect()
}

/// The piece aliases of every `{{urn:<piece>}}` (no identity) in `text`.
pub fn bare_urn_pieces(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("{{urn:") {
        let after = &rest[i + 6..];
        let Some(j) = after.find("}}") else { break };
        if !after[..j].contains(':') {
            out.push(&after[..j]);
        }
        rest = &after[j + 2..];
    }
    out
}

fn get() -> String {
    "get".into()
}

// ---- state -----------------------------------------------------------------------------------

/// What the runner knows of an `org` identity beyond its API key. Never printed.
#[derive(Debug, Clone)]
pub(super) struct Account {
    pub username: String,
    pub user_id: String,
    pub current: Secret,
    pub previous: Option<Secret>,
    pub session: Option<Secret>,
    pub previous_session: Option<Secret>,
}

/// Replaces each `{{urn:<piece>:<as>}}` in `text` with what `lookup(piece, as)` finds
/// (percent-encoded with `encode`). `Err` names the first one with no URN. `{{urn:<piece>}}`
/// (no identity) is left alone: the world substitution owns it.
pub fn expand_urns(
    text: &str,
    encode: bool,
    mut lookup: impl FnMut(&str, &str) -> Option<String>,
) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("{{urn:") {
        let after = &rest[i + 6..];
        let Some(j) = after.find("}}") else { break };
        let inner = &after[..j];
        out.push_str(&rest[..i]);
        match inner.split_once(':') {
            Some((piece, who)) => {
                let urn = lookup(piece, who).ok_or_else(|| inner.to_string())?;
                out.push_str(&if encode { crate::api::seg(&urn) } else { urn });
            }
            None => out.push_str(&rest[i..i + 6 + j + 2]),
        }
        rest = &after[j + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

fn product(expected: impl Into<String>, observed: impl Into<String>) -> Fail {
    Fail::new(Class::Product, expected, observed)
}

fn scenario(expected: impl Into<String>, observed: impl Into<String>) -> Fail {
    Fail::new(Class::Scenario, expected, observed)
}

/// `text` with every non-empty secret hidden.
fn scrub(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for s in secrets.iter().filter(|s| !s.is_empty()) {
        out = out.replace(s, "<secret>");
    }
    out
}

impl Engine {
    fn account(&self, alias: &str) -> Result<&Account, Fail> {
        self.ctx.accounts.get(alias).ok_or_else(|| {
            scenario(
                format!(
                    "`{alias}` is an org piece of a member role in `given` (it has a password)"
                ),
                "no such identity",
            )
        })
    }

    fn account_mut(&mut self, alias: &str) -> Result<&mut Account, Fail> {
        if !self.ctx.accounts.contains_key(alias) {
            self.account(alias)?;
        }
        Ok(self.ctx.accounts.get_mut(alias).expect("checked"))
    }

    pub(super) fn login(&mut self, l: &Login) -> Result<(), Fail> {
        let acc = self.account(&l.as_)?.clone();
        let password = match l.password {
            LoginPassword::Current => acc.current.clone(),
            LoginPassword::Previous => acc.previous.clone().ok_or_else(|| {
                scenario(
                    format!(
                        "`{}` has a previous password (a successful `change-password` before this step)",
                        l.as_
                    ),
                    "none yet",
                )
            })?,
        };
        let want = format!(
            "POST /v1/login as `{}` with the {} password is {}",
            l.as_,
            match l.password {
                LoginPassword::Current => "current",
                LoginPassword::Previous => "previous",
            },
            if l.refused {
                "refused (401)"
            } else {
                "accepted (200)"
            }
        );
        let r = self
            .api
            .call(
                reqwest::Method::POST,
                "/v1/login",
                Some(&json!({ "username": l.case.apply(&acc.username), "password": password.0 })),
                None,
                false,
            )
            .map_err(conn)?;
        let token = r.json()["token"].as_str().unwrap_or_default().to_string();
        let seen = |r: &crate::api::Reply| {
            // The success body carries tokens: only the status is shown for it.
            if r.ok() {
                format!("{} (body hidden)", r.status)
            } else {
                scrub(&format!("{} {}", r.status, r.body), &[&password.0])
            }
        };
        if l.refused {
            if r.status != 401 {
                return Err(product(want, seen(&r)));
            }
            return Ok(());
        }
        if r.status != 200 {
            return Err(product(want, seen(&r)));
        }
        if token.is_empty() {
            return Err(product(want, "200 without a token"));
        }
        // The session must be the identity's own (a wrong account would make every later step lie).
        let who = r.json()["userId"].as_str().unwrap_or_default().to_string();
        if !who.is_empty() && who != acc.user_id {
            return Err(Fail::new(
                Class::Harness,
                format!("the session of `{}` belongs to its user id", l.as_),
                "a login answered for another user id",
            ));
        }
        if let Some(f) = &l.fields {
            let f = self.expand_fields(f)?;
            let bad = login_field_problems(&r.json(), &f, &[&password.0]);
            if !bad.is_empty() {
                return Err(product(
                    format!("{want} with the expected fields"),
                    bad.join("; "),
                ));
            }
        }
        let acc = self.account_mut(&l.as_)?;
        if let Some(old) = acc.session.take() {
            acc.previous_session = Some(old);
        }
        acc.session = Some(Secret(token));
        Ok(())
    }

    pub(super) fn change_password(&mut self, c: &ChangePassword) -> Result<(), Fail> {
        let acc = match &c.as_ {
            Some(a) => self.ctx.accounts.get(a).cloned(),
            None => None,
        };
        let who = c.as_.as_deref().unwrap_or("the bootstrap key");
        let bearer = match c.via {
            ChangeVia::Session => {
                let a = c.as_.as_deref().ok_or_else(|| {
                    scenario(
                        "`as` with `via: session` (the bootstrap key has no session)",
                        "no `as`",
                    )
                })?;
                self.account(a)?
                    .session
                    .clone()
                    .ok_or_else(|| {
                        scenario(
                            format!("a session for `{a}` (a `login` step before this one)"),
                            "none yet",
                        )
                    })?
                    .0
            }
            ChangeVia::Key => match &c.as_ {
                Some(a) => self
                    .key_of(Some(a))?
                    .unwrap_or_else(|| self.api.key().to_string()),
                None => self.api.key().to_string(),
            },
        };
        let current_right = acc.as_ref().map(|a| a.current.0.clone());
        let current = match c.current {
            CurrentForm::Right => current_right.clone().unwrap_or_else(|| secret_hex(24)),
            CurrentForm::Wrong => secret_hex(24),
        };
        let new = match c.new {
            NewForm::Fresh => secret_hex(24),
            NewForm::Same => current_right.clone().unwrap_or_else(|| current.clone()),
        };
        let want = format!(
            "POST /v1/me/password as {who} via {} answers {}{}",
            match c.via {
                ChangeVia::Session => "its session",
                ChangeVia::Key => "its key",
            },
            c.status,
            c.contains
                .as_deref()
                .map(|s| format!(" with `{s}`"))
                .unwrap_or_default()
        );
        let r = self
            .api
            .call(
                reqwest::Method::POST,
                "/v1/me/password",
                Some(&json!({ "currentPassword": current, "newPassword": new })),
                Some(&bearer),
                c.idempotency_key,
            )
            .map_err(conn)?;
        let hidden = [bearer.as_str(), current.as_str(), new.as_str()];
        let seen = scrub(&format!("{} {}", r.status, r.body), &hidden);
        if r.status != c.status {
            return Err(product(want, seen));
        }
        if let Some(sub) = &c.contains {
            if !r.body.contains(sub.as_str()) {
                return Err(product(want, seen));
            }
        }
        if r.status == 200 && c.current == CurrentForm::Right && c.new == NewForm::Fresh {
            if let Some(a) = c
                .as_
                .as_deref()
                .filter(|a| self.ctx.accounts.contains_key(*a))
            {
                let acc = self.account_mut(a)?;
                acc.previous = Some(acc.current.clone());
                acc.current = Secret(new);
            }
        }
        Ok(())
    }

    /// `text` with every `{<alias>.userId|username|USERNAME}` replaced; `encode` percent-encodes
    /// each value (for a path segment).
    pub(super) fn expand(&self, text: &str, encode: bool) -> Result<String, Fail> {
        let mut out = text.to_string();
        for (alias, word) in placeholders(text) {
            if !PLACEHOLDER_FIELDS.contains(&word) {
                continue;
            }
            let acc = self.account(alias)?;
            let value = match word {
                "userId" => acc.user_id.clone(),
                "username" => acc.username.clone(),
                _ => acc.username.to_ascii_uppercase(),
            };
            let value = if encode {
                crate::api::seg(&value)
            } else {
                value
            };
            out = out.replace(&format!("{{{alias}.{word}}}"), &value);
        }
        if out.contains("{tag}") {
            let token = unique_token(&[&self.ctx.scenario_id, &self.eff_tag().0]);
            out = out.replace("{tag}", &token);
        }
        Ok(out)
    }

    /// `fields` with placeholders expanded in the keys as well as in the string values.
    pub(super) fn expand_fields(
        &self,
        f: &std::collections::BTreeMap<String, serde_yaml::Value>,
    ) -> Result<std::collections::BTreeMap<String, serde_yaml::Value>, Fail> {
        f.iter()
            .map(|(k, v)| {
                let k = self.expand_draft_urns(&self.expand(k, false)?, false)?;
                Ok((k, self.expand_field_value(v)?))
            })
            .collect()
    }

    /// A field value that is one placeholder alone (`"{{at}}"`) and expands to a whole number
    /// is compared as that number: a remembered field is kept as text, so a remembered number
    /// would otherwise never match the number it came from. Every other value expands as text.
    fn expand_field_value(&self, v: &serde_yaml::Value) -> Result<serde_yaml::Value, Fail> {
        let out = self.expand_value(v)?;
        if let (Some(raw), Some(text)) = (v.as_str(), out.as_str()) {
            let lone =
                raw.starts_with("{{") && raw.ends_with("}}") && raw.matches("{{").count() == 1;
            if lone {
                if let Ok(n) = text.parse::<i64>() {
                    return Ok(serde_yaml::Value::Number(n.into()));
                }
            }
        }
        Ok(out)
    }

    pub(super) fn expand_value(&self, v: &serde_yaml::Value) -> Result<serde_yaml::Value, Fail> {
        use serde_yaml::Value as Y;
        Ok(match v {
            Y::String(s) => Y::String(self.expand_draft_urns(&self.expand(s, false)?, false)?),
            Y::Mapping(m) => {
                let mut out = serde_yaml::Mapping::new();
                for (k, v) in m {
                    out.insert(k.clone(), self.expand_value(v)?);
                }
                Y::Mapping(out)
            }
            Y::Sequence(q) => Y::Sequence(
                q.iter()
                    .map(|v| self.expand_value(v))
                    .collect::<Result<_, _>>()?,
            ),
            other => other.clone(),
        })
    }

    /// `{{value:<alias>}}` in a request body: the value the runner made for a `secret` piece. Only
    /// here, so that no message or path can carry one.
    fn expand_secret_values(&self, body: &mut serde_json::Value) {
        match body {
            serde_json::Value::String(text) => {
                for (alias, value) in &self.ctx.secrets {
                    *text = text.replace(&format!("{{{{value:{alias}}}}}"), &value.0);
                }
            }
            serde_json::Value::Array(items) => {
                items.iter_mut().for_each(|v| self.expand_secret_values(v))
            }
            serde_json::Value::Object(fields) => fields
                .values_mut()
                .for_each(|v| self.expand_secret_values(v)),
            _ => {}
        }
    }

    /// An `app` piece: the App as the first `requires` org identity, then one App key. A refusal
    /// of either call is the product's answer (class `product`, at `given`); the key is never
    /// printed.
    pub(super) fn make_app_piece(
        &mut self,
        sc: &crate::scenario::Scenario,
        alias: &str,
        wp: &crate::world::WorldPiece,
        name: &str,
    ) -> Result<(), Fail> {
        let owner = wp
            .requires
            .iter()
            .find(|r| {
                self.ctx
                    .pieces
                    .get(*r)
                    .is_some_and(|p| p.kind == PieceKind::Org)
            })
            .cloned()
            .ok_or_else(|| {
                scenario(
                    format!("app piece `{alias}` requires an org piece (its owner)"),
                    "missing",
                )
            })?;
        let agent = wp.agent.clone().unwrap_or_default();
        let urn = self
            .ctx
            .pieces
            .get(&agent)
            .filter(|p| p.kind == PieceKind::Agent)
            .map(|p| p.urn.clone())
            .ok_or_else(|| {
                scenario(
                    format!("app piece `{alias}` requires its `agent` piece `{agent}`"),
                    "missing",
                )
            })?;
        let owner_key = self.key_of(Some(&owner))?;
        let bearer = owner_key
            .clone()
            .unwrap_or_else(|| self.api.key().to_string());
        let app_name = wp
            .body
            .as_ref()
            .and_then(|b| b["name"].as_str())
            .map(|n| n.replace("{{name}}", name))
            .unwrap_or_else(|| name.to_string());
        let mut body = json!({ "name": app_name, "agentUrn": urn });
        if let Some(v) = &wp.version {
            body["agentVersion"] = json!(v);
        }
        let idem = format!("e2e-{}-{}-app-{}", self.eff_tag().0, sc.id, alias);
        let r = self
            .api
            .call_keyed(
                reqwest::Method::POST,
                "/v1/apps",
                Some(&body),
                Some(&bearer),
                Some(&idem),
            )
            .map_err(conn)?;
        let app_id = r.json()["appId"].as_str().unwrap_or_default().to_string();
        if !r.ok() || app_id.is_empty() {
            return Err(Fail::new(
                Class::Product,
                format!("POST /v1/apps for app piece `{alias}` creates the App"),
                format!("{} {}", r.status, r.body),
            ));
        }
        let r = self
            .api
            .call_keyed(
                reqwest::Method::POST,
                &format!("/v1/apps/{}/keys", crate::api::seg(&app_id)),
                Some(&match &wp.capabilities {
                    Some(c) => json!({ "name": "e2e", "capabilities": c }),
                    None => json!({ "name": "e2e" }),
                }),
                Some(&bearer),
                Some(&format!("{idem}-key")),
            )
            .map_err(conn)?;
        // The success body carries the secret: it is never printed.
        let secret = r.json()["secret"].as_str().unwrap_or_default().to_string();
        if !r.ok() || secret.is_empty() {
            return Err(Fail::new(
                Class::Product,
                format!("POST /v1/apps/<id>/keys for app piece `{alias}` mints an App key"),
                if r.ok() {
                    "200 without a secret".to_string()
                } else {
                    format!("{} {}", r.status, r.body)
                },
            ));
        }
        let reply = r.json();
        let key_id = reply["key"]["keyId"]["urn"]
            .as_str()
            .or_else(|| reply["key"]["keyId"].as_str())
            .unwrap_or_default()
            .to_string();
        self.ctx.cli_vars.insert(format!("app:{alias}"), app_id);
        self.ctx.apps.insert(
            alias.to_string(),
            AppRec {
                key_id,
                owner_key,
                secret: Secret(secret),
            },
        );
        Ok(())
    }

    /// Revokes the App keys the scenario's `app` pieces minted (best effort, as the owner).
    pub(super) fn revoke_app_keys(&mut self) {
        for (_, a) in std::mem::take(&mut self.ctx.apps) {
            if a.key_id.is_empty() {
                continue;
            }
            let _ = self.api.delete_as(
                a.owner_key.as_deref(),
                &format!("/v1/keys/{}", crate::api::seg(&a.key_id)),
            );
        }
    }

    pub(super) fn identity_request(
        &mut self,
        x: &IdentityRequest,
        scenario_id: &str,
    ) -> Result<(), Fail> {
        // An `org` piece of role Owner is no second identity: it has no account, and its key is
        // the bootstrap key. `credential: key` as such a piece acts as the bootstrap key (an
        // admin's read of every draft).
        let owner_key = matches!(x.credential, Credential::Key)
            && !self.ctx.accounts.contains_key(&x.as_)
            && self
                .ctx
                .pieces
                .get(&x.as_)
                .is_some_and(|p| p.kind == PieceKind::Org);
        let acc = if owner_key || matches!(x.credential, Credential::AppKey) {
            None
        } else {
            Some(self.account(&x.as_)?.clone())
        };
        let (bearer, shown) = match x.credential {
            Credential::Session => (
                acc.and_then(|a| a.session).map(|s| s.0),
                "a login session (a `login` step before this one)",
            ),
            Credential::PreviousSession => (
                acc.and_then(|a| a.previous_session).map(|s| s.0),
                "a previous session (two `login` steps before this one)",
            ),
            Credential::Key if owner_key => (Some(self.api.key().to_string()), "an API key"),
            Credential::Key => (self.key_of(Some(&x.as_))?, "an API key"),
            Credential::AppKey => (
                self.ctx.apps.get(&x.as_).map(|a| a.secret.0.clone()),
                "an App key (an `app` piece in `given`)",
            ),
        };
        let bearer =
            bearer.ok_or_else(|| scenario(format!("{shown} for `{}`", x.as_), "none yet"))?;
        let method = match x.method.to_lowercase().as_str() {
            "get" => reqwest::Method::GET,
            "post" => reqwest::Method::POST,
            "put" => reqwest::Method::PUT,
            "patch" => reqwest::Method::PATCH,
            "delete" => reqwest::Method::DELETE,
            other => {
                return Err(scenario(
                    "a method of get, post, put, patch or delete",
                    other.to_string(),
                ))
            }
        };
        let fields = match &x.fields {
            Some(f) => Some(self.expand_fields(f)?),
            None => None,
        };
        let write = method != reqwest::Method::GET;
        let body = match &x.body {
            Some(b) => {
                let mut body = serde_json::to_value(self.expand_value(b)?)
                    .map_err(|e| scenario("a body that maps to JSON", e.to_string()))?;
                self.expand_secret_values(&mut body);
                Some(body)
            }
            None => (method == reqwest::Method::POST).then(|| json!({})),
        };
        // `{<alias>.userId}` placeholders first, then `{{urn:<piece>:<as>}}`.
        let path = self.expand(&x.path, true)?;
        let path = self.expand_draft_urns(&path, true)?;
        let contains = x
            .contains
            .as_deref()
            .map(|t| {
                self.expand(t, false)
                    .and_then(|t| self.expand_draft_urns(&t, false))
            })
            .transpose()?;
        let lacks = x
            .lacks
            .as_deref()
            .map(|t| {
                self.expand(t, false)
                    .and_then(|t| self.expand_draft_urns(&t, false))
            })
            .transpose()?;
        let want = format!(
            "{} {} as `{}` with {} answers {}",
            x.method.to_uppercase(),
            path,
            x.as_,
            match x.credential {
                Credential::Session => "its session",
                Credential::PreviousSession => "its previous session",
                Credential::Key => "its key",
                Credential::AppKey => "its App key",
            },
            x.status
        );
        if x.path.starts_with("/v1/node/primary-agent") && write {
            self.node_primary_touched = true;
        }
        if x.path.starts_with("/v1/node/allowed-models") && write {
            self.node_models_touched = true;
        }
        if x.path.starts_with("/v1/node/models/") && write {
            self.node_records_touched = true;
        }
        if x.path.starts_with("/v1/node/theme") && write {
            self.node_theme_touched = true;
        }
        if x.path.starts_with("/v1/node/sharing") && write {
            self.node_sharing_touched = true;
        }
        if x.path.starts_with("/v1/node/voice") && write {
            self.node_voice_touched = true;
        }
        let idem = match (&x.idempotency_key, write) {
            (Some(IdempotencyKey::Omit(_)), true) => None,
            (Some(IdempotencyKey::Fixed(k)), true) => {
                Some(format!("e2e-{}-{}-{}", self.eff_tag().0, scenario_id, k))
            }
            (None, true) => Some(self.api.fresh_key()),
            _ => None,
        };
        if x.is_raw() {
            return self.identity_request_raw(
                x,
                method,
                &path,
                &want,
                &bearer,
                idem.as_deref(),
                contains,
                lacks,
                fields,
                body,
            );
        }
        let r = self
            .api
            .call_keyed(method, &path, body.as_ref(), Some(&bearer), idem.as_deref())
            .map_err(conn)?;
        if path.starts_with("/v1/node/allowed-models")
            && write
            && r.ok()
            && body
                .as_ref()
                .is_some_and(|b| b.get("runCostLimitMicro").is_some())
        {
            self.node_limit_touched = true;
        }
        if path.starts_with("/v1/node/allowed-models")
            && r.ok()
            && r.body.contains("\"documentReaderModel\":\"")
            && !r.body.contains("\"documentReaderModel\":\"\"")
        {
            self.node_reader_touched = true;
        }
        let seen = scrub(&format!("{} {}", r.status, r.body), &[&bearer]);
        if r.status != x.status {
            return Err(product(want, seen));
        }
        if let Some(sub) = &contains {
            if !r.body.contains(sub.as_str()) {
                return Err(product(format!("{want} with `{sub}`"), seen));
            }
        }
        if let Some(sub) = &lacks {
            if r.body.contains(sub.as_str()) {
                return Err(product(format!("{want} without `{sub}`"), seen));
            }
        }
        if let Some(fields) = fields {
            let bad = super::field_problems(&r.json(), &fields);
            if !bad.is_empty() {
                return Err(product(
                    format!("{want} with the expected fields"),
                    scrub(&bad.join("; "), &[&bearer]),
                ));
            }
        }
        if let Some(rem) = &x.remember {
            // `{{name:<piece>}}` in the path picks the Space of a given agent among many.
            let field = self.expand_draft_urns(rem.field.as_deref().unwrap_or(""), false)?;
            let found = super::get_path(&r.json(), &field).and_then(|v| match v {
                serde_json::Value::String(s) => Some(s.clone()),
                serde_json::Value::Number(n) => Some(n.to_string()),
                serde_json::Value::Bool(b) => Some(b.to_string()),
                _ => None,
            });
            match found {
                Some(v) => {
                    self.ctx.cli_vars.insert(rem.as_.clone(), v);
                }
                None => {
                    return Err(product(
                        format!("{want} with a string, number or bool at `{field}`"),
                        scrub(&seen, &[&bearer]),
                    ))
                }
            }
        }
        Ok(())
    }

    /// The raw variant of `identity_request`: a file as the body, headers and a digest on the answer.
    #[allow(clippy::too_many_arguments)]
    fn identity_request_raw(
        &mut self,
        x: &IdentityRequest,
        method: reqwest::Method,
        path: &str,
        want: &str,
        bearer: &str,
        idem: Option<&str>,
        contains: Option<String>,
        lacks: Option<String>,
        fields: Option<std::collections::BTreeMap<String, serde_yaml::Value>>,
        json_body: Option<serde_json::Value>,
    ) -> Result<(), Fail> {
        let mut req_headers = Vec::new();
        for (name, v) in x.request_headers.iter().flatten() {
            let v = self.expand_draft_urns(&self.expand(v, false)?, false)?;
            req_headers.push((name.clone(), v));
        }
        let content_type = match (&x.body_file, &json_body) {
            (None, Some(_)) => Some("application/json"),
            _ => x.content_type.as_deref(),
        };
        let body = match &x.body_file {
            Some(f) => {
                let file = std::path::Path::new("e2e")
                    .join("world")
                    .join("fixtures")
                    .join(f);
                let mut bytes = std::fs::read(&file).map_err(|e| {
                    Fail::new(
                        Class::Harness,
                        format!("read `bodyFile` {f}"),
                        format!("{}: {e}", file.display()),
                    )
                })?;
                if let Some(n) = x.pad_to {
                    if (bytes.len() as u64) < n {
                        bytes.resize(n as usize, 0);
                    }
                }
                Some(bytes)
            }
            None => json_body.as_ref().map(|b| b.to_string().into_bytes()),
        };
        let r = self
            .api
            .call_raw(
                method,
                path,
                body,
                content_type,
                Some(bearer),
                idem,
                &req_headers,
            )
            .map_err(conn)?;
        let text = String::from_utf8_lossy(&r.bytes).into_owned();
        let seen = scrub(&format!("{} {}", r.status, text), &[bearer]);
        if r.status != x.status {
            return Err(product(want.to_string(), seen));
        }
        if let Some(sub) = &contains {
            if !text.contains(sub.as_str()) {
                return Err(product(format!("{want} with `{sub}`"), seen));
            }
        }
        if let Some(sub) = &lacks {
            if text.contains(sub.as_str()) {
                return Err(product(format!("{want} without `{sub}`"), seen));
            }
        }
        if let Some(fields) = fields {
            let json = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
            let bad = super::field_problems(&json, &fields);
            if !bad.is_empty() {
                return Err(product(
                    format!("{want} with the expected fields"),
                    scrub(&bad.join("; "), &[bearer]),
                ));
            }
        }
        if let Some(h) = &x.headers {
            let bad = header_problems(&r.headers, h);
            if !bad.is_empty() {
                return Err(product(
                    format!("{want} with the expected headers"),
                    bad.join("; "),
                ));
            }
        }
        if let Some(rem) = &x.remember {
            let found = match (&rem.field, &rem.header) {
                (_, Some(h)) => r
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(h))
                    .map(|(_, v)| v.clone()),
                (Some(f), None) => {
                    let f = self.expand_draft_urns(f, false)?;
                    let json = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
                    super::get_path(&json, &f).and_then(|v| match v {
                        serde_json::Value::String(s) => Some(s.clone()),
                        serde_json::Value::Number(n) => Some(n.to_string()),
                        serde_json::Value::Bool(b) => Some(b.to_string()),
                        _ => None,
                    })
                }
                (None, None) => None,
            };
            match found {
                Some(v) => {
                    self.ctx.cli_vars.insert(rem.as_.clone(), v);
                }
                None => {
                    return Err(product(
                        format!("{want} with the remembered header or field"),
                        scrub(&seen, &[bearer]),
                    ))
                }
            }
        }
        if let Some(d) = &x.body_sha256 {
            use sha2::{Digest, Sha256};
            let want_hex = self.expand(d, false)?;
            let got: String = Sha256::digest(&r.bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            if !got.eq_ignore_ascii_case(&want_hex) {
                return Err(product(
                    format!("{want} with body sha256 {want_hex}"),
                    format!("sha256 {got}"),
                ));
            }
        }
        Ok(())
    }

    /// Writes a draft of the piece as `as`. The URN's `{{name}}` becomes
    /// `<piece>-<as>-<scenario>-<runTag>`, so each identity writes a row of its own and an owner
    /// check never decides the answer.
    pub(super) fn put_draft(&mut self, p: &PutDraft, scenario_id: &str) -> Result<(), Fail> {
        let key = self.key_of(p.as_.as_deref())?;
        let (kind, body) =
            self.draft_body_of(&p.piece, p.as_.as_deref(), p.urn_of.as_deref(), scenario_id)?;
        let coll = match kind {
            PieceKind::Playbook => "playbooks",
            PieceKind::Agent => "agents",
            _ => {
                return Err(scenario(
                    format!("`{}` is a playbook or agent piece", p.piece),
                    format!("kind {kind:?}"),
                ))
            }
        };
        let path = format!("/v1/{coll}");
        let want = format!(
            "PUT {path} as {} answers {}{}",
            p.as_
                .as_deref()
                .map(|a| format!("`{a}`"))
                .unwrap_or_else(|| "the bootstrap key".into()),
            p.status,
            p.contains
                .as_deref()
                .map(|s| format!(" with `{s}`"))
                .unwrap_or_default()
        );
        let r = self
            .api
            .put_as(key.as_deref(), &path, &body)
            .map_err(conn)?;
        let seen = match &key {
            Some(k) => scrub(&format!("{} {}", r.status, r.body), &[k]),
            None => format!("{} {}", r.status, r.body),
        };
        if r.status != p.status {
            return Err(product(want, seen));
        }
        if let Some(sub) = &p.contains {
            if !r.body.contains(sub.as_str()) {
                return Err(product(want, seen));
            }
        }
        Ok(())
    }

    /// Promotes or demotes an `org` identity as the bootstrap key. A refusal is the harness's
    /// failure, not the product's: the role change is arrangement, not the thing under test.
    pub(super) fn set_role(&mut self, s: &SetRole) -> Result<(), Fail> {
        let user_id = self.account(&s.as_)?.user_id.clone();
        let path = format!("/v1/users/{}/publish-grant", crate::api::seg(&user_id));
        let (verb, r) = match s.role {
            RoleChange::Publisher => ("POST", self.api.post(&path, &json!({})).map_err(conn)?),
            RoleChange::Member => ("DELETE", self.api.delete(&path).map_err(conn)?),
        };
        if !r.ok() {
            return Err(Fail::new(
                Class::Harness,
                format!("{verb} {path} for `{}` is accepted", s.as_),
                format!("{} {}", r.status, r.body),
            ));
        }
        Ok(())
    }

    pub(super) fn create_user(&mut self, c: &CreateUser, scenario_id: &str) -> Result<(), Fail> {
        let bearer = match &c.as_ {
            Some(a) => self
                .key_of(Some(a))?
                .unwrap_or_else(|| self.api.key().to_string()),
            None => self.api.key().to_string(),
        };
        let token = unique_token(&[scenario_id, &self.eff_tag().0]);
        let username = self.expand(&c.username, false)?.replace("{tag}", &token);
        let password = secret_hex(24);
        let mut body = json!({ "username": username, "password": password, "role": "member" });
        if let Some(id) = &c.user_id {
            body["userId"] = json!(id);
        }
        let want = format!(
            "POST /v1/users as {} for `{username}`{} answers {}{}",
            c.as_.as_deref().unwrap_or("the bootstrap key"),
            c.user_id
                .as_deref()
                .map(|i| format!(" with userId `{i}`"))
                .unwrap_or_default(),
            c.status,
            c.contains
                .as_deref()
                .map(|s| format!(" with `{s}`"))
                .unwrap_or_default()
        );
        let r = self
            .api
            .call(
                reqwest::Method::POST,
                "/v1/users",
                Some(&body),
                Some(&bearer),
                true,
            )
            .map_err(conn)?;
        let seen = scrub(&format!("{} {}", r.status, r.body), &[&bearer, &password]);
        if r.status != c.status {
            return Err(product(want, seen));
        }
        if let Some(sub) = &c.contains {
            if !r.body.contains(sub.as_str()) {
                return Err(product(want, seen));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_matchers() {
        let h = vec![("etag".to_string(), "\"ab12\"".to_string())];
        let want: std::collections::BTreeMap<String, serde_yaml::Value> =
            serde_yaml::from_str("{ etag: { matches: \"ab12\" }, x-missing: { present: false } }")
                .unwrap();
        assert!(header_problems(&h, &want).is_empty());
        let want: std::collections::BTreeMap<String, serde_yaml::Value> =
            serde_yaml::from_str("{ etag: \"ab12\", x-missing: { present: true } }").unwrap();
        assert_eq!(header_problems(&h, &want).len(), 2);
    }

    #[test]
    fn steps_parse_with_defaults_and_reject_unknown_keys() {
        let l: Login = serde_yaml::from_str("{ as: m }").unwrap();
        assert_eq!((l.password, l.refused), (LoginPassword::Current, false));
        let l: Login =
            serde_yaml::from_str("{ as: m, password: previous, refused: true }").unwrap();
        assert_eq!((l.password, l.refused), (LoginPassword::Previous, true));
        assert!(serde_yaml::from_str::<Login>("{ as: m, pasword: current }").is_err());
        assert!(serde_yaml::from_str::<Login>("{ password: current }").is_err());

        let c: ChangePassword = serde_yaml::from_str("{ as: m, status: 200 }").unwrap();
        assert_eq!(
            (c.via, c.current, c.new, c.idempotency_key),
            (ChangeVia::Session, CurrentForm::Right, NewForm::Fresh, true)
        );
        let c: ChangePassword = serde_yaml::from_str(
            "{ via: key, current: wrong, new: same, idempotencyKey: false, status: 403, contains: x }",
        )
        .unwrap();
        assert_eq!(
            (c.as_.as_deref(), c.via, c.current, c.new, c.idempotency_key),
            (
                None,
                ChangeVia::Key,
                CurrentForm::Wrong,
                NewForm::Same,
                false
            )
        );
        assert!(serde_yaml::from_str::<ChangePassword>("{ as: m }").is_err());
        assert!(serde_yaml::from_str::<ChangePassword>("{ status: 1, via: cookie }").is_err());

        let x: IdentityRequest = serde_yaml::from_str(
            "{ as: m, credential: previous-session, path: /v1/me, status: 401 }",
        )
        .unwrap();
        assert_eq!(
            (x.credential, x.method.as_str()),
            (Credential::PreviousSession, "get")
        );
        assert!(
            serde_yaml::from_str::<IdentityRequest>("{ as: m, path: /v1/me, status: 1 }").is_err()
        );
        assert_eq!((x.contains, x.lacks), (None, None));
        let x: IdentityRequest = serde_yaml::from_str(
            "{ as: m, credential: key, path: /v1/me, status: 200, contains: a, lacks: b }",
        )
        .unwrap();
        assert_eq!(
            (x.contains.as_deref(), x.lacks.as_deref()),
            (Some("a"), Some("b"))
        );
        let x: IdentityRequest = serde_yaml::from_str(
            "{ as: m, credential: key, path: /v1/me, status: 200, fields: { userId: { matches: '^usr_' } } }",
        )
        .unwrap();
        assert_eq!(x.fields.map(|f| f.len()), Some(1));
        let x: IdentityRequest = serde_yaml::from_str(
            "{ as: m, credential: key, method: put, path: /v1/x, status: 200, body: { a: 1 }, remember: { field: request.requestId, as: acr } }",
        )
        .unwrap();
        assert!(x.body.is_some());
        assert_eq!(
            x.remember.map(|r| (r.field, r.as_)),
            Some((Some("request.requestId".into()), "acr".into()))
        );
        assert!(serde_yaml::from_str::<IdentityRequest>(
            "{ as: m, credential: key, path: /v1/x, status: 200, remember: { field: a } }"
        )
        .is_err());
        let x: IdentityRequest = serde_yaml::from_str(
            "{ as: m, credential: key, method: post, path: /v1/x, status: 200, idempotencyKey: req }",
        )
        .unwrap();
        assert_eq!(x.idempotency_key, Some(IdempotencyKey::Fixed("req".into())));
        let x: IdentityRequest = serde_yaml::from_str(
            "{ as: m, credential: key, method: put, path: /v1/x, status: 400, idempotencyKey: false }",
        )
        .unwrap();
        assert_eq!(x.idempotency_key, Some(IdempotencyKey::Omit(false)));
        assert!(serde_yaml::from_str::<IdentityRequest>(
            "{ as: m, credential: key, path: /v1/x, status: 200 }"
        )
        .unwrap()
        .idempotency_key
        .is_none());
    }

    #[test]
    fn request_headers_and_remember_header_parse_and_make_the_step_raw() {
        let x: IdentityRequest = serde_yaml::from_str(
            "{ as: m, credential: key, path: /v1/pins, status: 304, requestHeaders: { If-None-Match: '{{etag}}' } }",
        )
        .unwrap();
        assert_eq!(
            x.request_headers
                .as_ref()
                .and_then(|h| h.get("If-None-Match"))
                .map(String::as_str),
            Some("{{etag}}")
        );
        assert!(x.is_raw());
        let x: IdentityRequest = serde_yaml::from_str(
            "{ as: m, credential: key, path: /v1/pins, status: 200, remember: { header: etag, as: etag } }",
        )
        .unwrap();
        let r = x.remember.as_ref().unwrap();
        assert_eq!(
            (r.field.as_deref(), r.header.as_deref()),
            (None, Some("etag"))
        );
        assert!(x.is_raw());
        // A field remember alone stays on the JSON path.
        let x: IdentityRequest = serde_yaml::from_str(
            "{ as: m, credential: key, path: /v1/x, status: 200, remember: { field: a.b, as: v } }",
        )
        .unwrap();
        assert!(!x.is_raw());
        assert!(serde_yaml::from_str::<IdentityRequest>(
            "{ as: m, credential: key, path: /v1/x, status: 200, requestHeaders: { A: 1 } }"
        )
        .is_ok());
    }

    #[test]
    fn put_draft_and_set_role_parse_and_reject_unknown_keys() {
        let p: PutDraft = serde_yaml::from_str("{ piece: probe, status: 403 }").unwrap();
        assert_eq!((p.as_.as_deref(), p.contains.as_deref()), (None, None));
        let p: PutDraft =
            serde_yaml::from_str("{ piece: probe, as: m, status: 403, contains: x }").unwrap();
        assert_eq!(
            (p.as_.as_deref(), p.contains.as_deref()),
            (Some("m"), Some("x"))
        );
        assert!(serde_yaml::from_str::<PutDraft>("{ as: m, status: 200 }").is_err());
        assert!(serde_yaml::from_str::<PutDraft>("{ piece: p, status: 200, lacks: x }").is_err());
        let p: PutDraft =
            serde_yaml::from_str("{ piece: probe, as: m2, urnOf: m1, status: 400 }").unwrap();
        assert_eq!(p.urn_of.as_deref(), Some("m1"));
        let p: PutDraft = serde_yaml::from_str("{ piece: probe, status: 200 }").unwrap();
        assert_eq!(p.urn_of, None);
        assert!(serde_yaml::from_str::<PutDraft>("{ piece: p, status: 200, urn_of: m1 }").is_err());

        let r: SetRole = serde_yaml::from_str("{ as: m, role: publisher }").unwrap();
        assert_eq!(r.role, RoleChange::Publisher);
        let r: SetRole = serde_yaml::from_str("{ as: m, role: member }").unwrap();
        assert_eq!(r.role, RoleChange::Member);
        assert!(serde_yaml::from_str::<SetRole>("{ as: m, role: owner }").is_err());
        assert!(serde_yaml::from_str::<SetRole>("{ role: member }").is_err());
    }

    #[test]
    fn urn_placeholders_expand_per_identity_and_encode_in_paths() {
        let find = |piece: &str, who: &str| {
            (piece == "probe" && who == "pub").then(|| "urn:vam:agent:h/e2e/probe-pub".to_string())
        };
        assert_eq!(
            expand_urns("/v1/agents/{{urn:probe:pub}}/versions", true, find).unwrap(),
            "/v1/agents/urn%3Avam%3Aagent%3Ah%2Fe2e%2Fprobe-pub/versions"
        );
        assert_eq!(
            expand_urns("a {{urn:probe:pub}} b {{urn:probe:pub}}", false, find).unwrap(),
            "a urn:vam:agent:h/e2e/probe-pub b urn:vam:agent:h/e2e/probe-pub"
        );
        assert_eq!(
            expand_urns("{{urn:probe:member}}", false, find).unwrap_err(),
            "probe:member"
        );
        // The world's own `{{urn:<piece>}}` and plain text pass through.
        assert_eq!(
            expand_urns("x {{urn:probe}} {{name}} {{urn:", false, find).unwrap(),
            "x {{urn:probe}} {{name}} {{urn:"
        );
    }

    #[test]
    fn login_case_and_create_user_parse() {
        let l: Login = serde_yaml::from_str("{ as: m, case: upper }").unwrap();
        assert_eq!(l.case, LoginCase::Upper);
        let l: Login = serde_yaml::from_str("{ as: m }").unwrap();
        assert_eq!(l.case, LoginCase::AsCreated);
        assert_eq!(LoginCase::Upper.apply("Ab+c@Ex.Test"), "AB+C@EX.TEST");
        assert_eq!(LoginCase::Lower.apply("Ab+c@Ex.Test"), "ab+c@ex.test");
        assert_eq!(LoginCase::AsCreated.apply("Ab+c@Ex.Test"), "Ab+c@Ex.Test");
        assert!(serde_yaml::from_str::<Login>("{ as: m, case: title }").is_err());
        let c: CreateUser =
            serde_yaml::from_str("{ username: x, userId: usr_a, status: 400 }").unwrap();
        assert_eq!((c.as_, c.user_id.as_deref()), (None, Some("usr_a")));
        assert!(serde_yaml::from_str::<CreateUser>("{ username: x }").is_err());
        assert!(serde_yaml::from_str::<CreateUser>("{ status: 200 }").is_err());
    }

    #[test]
    fn placeholders_are_found_and_plain_braces_are_not() {
        assert_eq!(
            placeholders(
                "/v1/users/{member.userId}/keys {a-b.USERNAME} {{name}} {contains} {x.y.z}"
            ),
            vec![("member", "userId"), ("a-b", "USERNAME")]
        );
        assert_eq!(unique_token(&["a", "b"]), unique_token(&["a", "b"]));
        assert_ne!(unique_token(&["a", "b"]), unique_token(&["a", "c"]));
        assert_eq!(unique_token(&["a"]).len(), 8);
    }

    #[test]
    fn login_fields_are_matched_on_the_answer() {
        let l: Login = serde_yaml::from_str(
            "{ as: m, fields: { displayName: Ada, extra: { absent: true } } }",
        )
        .unwrap();
        let fields = l.fields.unwrap();
        let answer = json!({ "token": "tok-123", "refreshToken": "ref-456", "displayName": "Ada" });
        assert!(login_field_problems(&answer, &fields, &[]).is_empty());
        let wrong = json!({ "token": "tok-123", "refreshToken": "ref-456" });
        let bad = login_field_problems(&wrong, &fields, &[]);
        assert_eq!(bad.len(), 1);
        assert!(bad[0].starts_with("displayName: absent"));
        // A token matched as a value never shows in the failure.
        let fields = serde_yaml::from_str("{ token: other }").unwrap();
        let bad = login_field_problems(&wrong, &fields, &[]);
        assert!(!bad.join(" ").contains("tok-123"), "{bad:?}");
        assert!(bad[0].contains("<secret>"), "{bad:?}");
        let m: Login = serde_yaml::from_str("{ as: m }").unwrap();
        assert!(m.fields.is_none());
    }

    #[test]
    fn fields_keys_expand_placeholders() {
        let fields: std::collections::BTreeMap<String, serde_yaml::Value> = serde_yaml::from_str(
            "{ 'users.userId={member.userId}.displayName': Ada, 'a.{{made}}.b': { absent: true } }",
        )
        .unwrap();
        let texts = fields_texts(&fields);
        assert!(texts.contains(&"users.userId={member.userId}.displayName".to_string()));
        assert!(texts.contains(&"Ada".to_string()));
        let found: Vec<_> = texts.iter().flat_map(|t| placeholders(t)).collect();
        assert_eq!(found, vec![("member", "userId")]);
    }

    #[test]
    fn secrets_never_reach_a_message() {
        assert_eq!(
            scrub("403 old=abc new=def", &["abc", "def", ""]),
            "403 old=<secret> new=<secret>"
        );
    }

    #[test]
    fn alias_and_tag_placeholders_expand_in_chat_and_expect() {
        let mut e = crate::engine::tests::engine_with_people();
        e.ctx.scenario_id = "some-scenario".into();
        e.ctx.cli_vars.insert("rq_thread".into(), "thr_1".into());
        let text = e
            .expand_chat_text(
                "Ask {ada.username} ({ada.USERNAME}) {ada.userId} {tag} {{rq_thread}}",
            )
            .unwrap();
        let token = unique_token(&["some-scenario", &e.eff_tag().0]);
        assert_eq!(
            text,
            format!("Ask Ada.Lovelace@x.test (ADA.LOVELACE@X.TEST) usr_aaa {token} thr_1")
        );
        // A matcher value is expanded through every nesting level.
        let mut v: serde_yaml::Value =
            serde_yaml::from_str("{ contains: ['To ', '@{ada.username}'], n: 1 }").unwrap();
        e.expand_chat_words_in(&mut v).unwrap();
        assert_eq!(v["contains"][1].as_str(), Some("@Ada.Lovelace@x.test"));
        // Unknown alias is a scenario error, plain braces are left alone.
        assert!(e.expand_chat_text("{zed.userId}").is_err());
        assert_eq!(
            e.expand_chat_text("{contains} {{x}}").unwrap(),
            "{contains} {{x}}"
        );
    }
}
