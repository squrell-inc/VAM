//! Short-lived tokens of the secrets whose key type sends one (`client_credentials` and
//! `google_service_account`): the token request, and the tokens and pauses kept in memory.
//!
//! Nothing here is written down: not a token, not an answer of a token address. A token belongs to
//! one save of one row (its nonce, which is new at every save), so a changed secret never uses an
//! old token. VAM asks only when a call needs a token, and once for all calls that wait for it.

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use reqwest::blocking::{Client, Response};
use secrecy::{ExposeSecret, SecretString};
use tokio::sync::watch;
use url::Url;
use vam_network::{SecretToken, TokenWait, VamNetworkError};
use vam_security::ssrf_guard::{
    is_restricted_ip_strict, HostResolver, PinError, PinnedUrl, SystemResolver,
};
use vam_spec::secret_auth::{GoogleKeyFile, SecretAuth, GOOGLE_TOKEN_URL};

use super::{note_secret_use, SecretKind, SecretScope, SecretsVault, StoredRow};
use crate::mcp_oauth_refresh::{
    client_builder, mapped_loopback, with_basic_client_auth, KNOWN_OAUTH_ERRORS,
};

const GOOGLE_GRANT: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";

const MAX_ANSWER: u64 = 64 * 1024;
const MAX_LIFE: Duration = Duration::from_secs(24 * 60 * 60);
const UNKNOWN_LIFE: Duration = Duration::from_secs(5 * 60);
/// A token is renewed when less than this is left, or less than a quarter of its life.
const RENEW_BEFORE: Duration = Duration::from_secs(120);
const PAUSE_AFTER_REFUSAL: Duration = Duration::from_secs(60);
const PAUSE_AFTER_FAILURE: Duration = Duration::from_secs(10);
/// A 401 drops only a token that is at least this old, so that a service that always answers 401
/// doesn't cause a token request for each call.
const DROP_ON_401_AFTER: Duration = Duration::from_secs(60);
/// How many secrets have a token or a pause in memory.
const MAX_KEPT: usize = 1000;

/// An error code of the token address from the fixed list, or its status. Nothing else of its
/// answer is ever repeated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Refusal {
    status: u16,
    code: Option<&'static str>,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.code {
            Some(code) => f.write_str(code),
            None => write!(f, "HTTP {}", self.status),
        }
    }
}

/// Why there is no token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NoToken {
    Client(Refusal),
    Google(Refusal),
    Scopes,
    Address(Refusal),
    /// 429: a refusal that the agent sees as "try again later".
    Busy,
    NoAnswer,
    NotPublic,
    Unusable,
    Changed,
}

impl NoToken {
    /// What the agent is told. The secret's name comes last, because the proxy cuts a refusal at
    /// 200 bytes.
    fn text(self, name: &str) -> String {
        match self {
            Self::Client(refusal) => format!(
                "The service refused the client id and secret ({refusal}). Check them in Settings: {name}"
            ),
            Self::Google(refusal) => format!(
                "Google refused the key file ({refusal}). Check the key, its scopes and this node's clock: {name}"
            ),
            Self::Scopes => format!(
                "The token address refused the scopes (invalid_scope). Check them in Settings: {name}"
            ),
            Self::Address(refusal) => format!(
                "The token address answered {refusal}. Check the address in Settings: {name}"
            ),
            Self::Busy | Self::NoAnswer => {
                format!("The token address doesn't answer now. Try again later: {name}")
            }
            Self::NotPublic => format!("The token address isn't a public address: {name}"),
            Self::Unusable => format!("The token address gave no usable token: {name}"),
            Self::Changed => {
                format!("The secret was changed. Send the request again: {name}")
            }
        }
    }

    /// [`Self::text`] for the company's key of the connector `name`: only an admin can do
    /// something about it.
    pub(super) fn company_text(self, name: &str) -> String {
        let what = match self {
            Self::Client(refusal) => {
                format!("The service refused the client id and secret ({refusal}).")
            }
            Self::Google(refusal) => format!("Google refused the key file ({refusal})."),
            Self::Scopes => "The token address refused the scopes (invalid_scope).".into(),
            Self::Address(refusal) => format!("The token address answered {refusal}."),
            Self::Busy | Self::NoAnswer => {
                "The token address doesn't answer now. Try again later.".into()
            }
            Self::NotPublic => "The token address isn't a public address.".into(),
            Self::Unusable => "The token address gave no usable token.".into(),
            Self::Changed => "The secret was changed. Send the request again.".into(),
        };
        format!("{what} Ask an admin to check `{name}` in Connectors")
    }

    /// How long the same reason is given without a new token request.
    fn pause(self) -> Option<Duration> {
        match self {
            Self::Client(_) | Self::Google(_) | Self::Scopes | Self::Address(_) | Self::Busy => {
                Some(PAUSE_AFTER_REFUSAL)
            }
            Self::NoAnswer | Self::NotPublic | Self::Unusable => Some(PAUSE_AFTER_FAILURE),
            Self::Changed => None,
        }
    }
}

/// One save of one row.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct TokenKey {
    scope: &'static str,
    owner: String,
    name: String,
    nonce: Vec<u8>,
}

impl TokenKey {
    pub(super) fn of(row: &StoredRow) -> Self {
        Self {
            scope: row.meta.scope.as_str(),
            owner: row.meta.owner_user_id.clone(),
            name: row.meta.binding_id.clone(),
            nonce: row.nonce.clone(),
        }
    }
}

pub(super) type Outcome = Result<SecretToken, NoToken>;
pub(super) type Waiting = watch::Receiver<Option<Outcome>>;

enum State {
    /// Nothing to use now. The next call asks.
    Idle,
    Fetching(Waiting),
    Have {
        token: SecretToken,
        got: Instant,
        renew: Instant,
    },
    Paused {
        why: NoToken,
        until: Instant,
    },
}

struct Entry {
    state: State,
    /// The client secret goes in the form first, because that worked.
    form_first: bool,
    /// When it was last asked for, as a count.
    used: u64,
}

#[derive(Default)]
struct Kept {
    entries: HashMap<TokenKey, Entry>,
    clock: u64,
    last_id: u64,
}

/// The tokens and pauses of a node.
#[derive(Default)]
pub(super) struct TokenStore(Mutex<Kept>);

impl std::fmt::Debug for TokenStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenStore").finish_non_exhaustive()
    }
}

/// What a call finds when it needs a token.
enum Claim {
    Ready(Outcome),
    Wait(Waiting),
    /// This call must see to the token request, and settle it.
    Ask {
        answer: watch::Sender<Option<Outcome>>,
        waiting: Waiting,
        form_first: bool,
    },
}

/// A usable answer of a token address.
struct Fetched {
    token: SecretString,
    made_with: Vec<SecretString>,
    life: Duration,
    /// When the request was sent: the life counts from there.
    sent: Instant,
    used_form: bool,
}

impl TokenStore {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn claim(&self, key: &TokenKey, now: Instant) -> Claim {
        let mut kept = self.kept();
        kept.clock += 1;
        let used = kept.clock;
        if !kept.entries.contains_key(key) && kept.entries.len() >= MAX_KEPT {
            let idle = kept
                .entries
                .iter()
                .filter(|(_, entry)| !matches!(entry.state, State::Fetching(_)))
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone());
            if let Some(idle) = idle {
                kept.entries.remove(&idle);
            }
        }
        let entry = kept.entries.entry(key.clone()).or_insert(Entry {
            state: State::Idle,
            form_first: false,
            used,
        });
        entry.used = used;
        match &entry.state {
            State::Have { token, renew, .. } if now < *renew => {
                return Claim::Ready(Ok(token.clone()))
            }
            State::Paused { why, until } if now < *until => return Claim::Ready(Err(*why)),
            State::Fetching(waiting) => return Claim::Wait(waiting.clone()),
            _ => {}
        }
        let (answer, waiting) = watch::channel(None);
        entry.state = State::Fetching(waiting.clone());
        Claim::Ask {
            answer,
            waiting,
            form_first: entry.form_first,
        }
    }

    /// Keeps the result of a token request, unless the secret was saved again or deleted.
    fn settle(&self, key: &TokenKey, result: Result<Fetched, NoToken>, now: Instant) -> Outcome {
        let mut kept = self.kept();
        kept.last_id += 1;
        let id = kept.last_id;
        let Some(entry) = kept.entries.get_mut(key) else {
            return Err(NoToken::Changed);
        };
        match result {
            Ok(fetched) => {
                let token = SecretToken {
                    id,
                    value: fetched.token,
                    made_with: fetched.made_with,
                };
                let margin = RENEW_BEFORE.min(fetched.life / 4);
                entry.form_first = fetched.used_form;
                entry.state = State::Have {
                    token: token.clone(),
                    got: now,
                    renew: fetched.sent + fetched.life - margin,
                };
                Ok(token)
            }
            Err(why) => {
                match why.pause() {
                    Some(pause) => {
                        entry.state = State::Paused {
                            why,
                            until: now + pause,
                        }
                    }
                    None => {
                        kept.entries.remove(key);
                    }
                }
                Err(why)
            }
        }
    }

    /// Drops everything about a secret that was saved again or deleted.
    pub(super) fn forget(&self, scope: SecretScope, owner: &str, name: &str) {
        self.kept().entries.retain(|key, _| {
            (key.scope, key.owner.as_str(), key.name.as_str()) != (scope.as_str(), owner, name)
        });
    }

    /// The service answered 401 to a call with this token.
    pub(super) fn refused(&self, token: &SecretToken, now: Instant) {
        for entry in self.kept().entries.values_mut() {
            if matches!(&entry.state, State::Have { token: kept, got, .. }
                if kept.id == token.id && now.saturating_duration_since(*got) >= DROP_ON_401_AFTER)
            {
                entry.state = State::Idle;
            }
        }
    }
}

/// Settles a token request however it ends, so that nobody waits for ever.
struct Request {
    vault: SecretsVault,
    key: TokenKey,
    answer: watch::Sender<Option<Outcome>>,
    settled: bool,
}

impl Request {
    fn settle(&mut self, result: Result<Fetched, NoToken>) {
        self.settled = true;
        // The secret may have been saved again or deleted since the request was sent.
        let result = result.and_then(|fetched| match self.vault.is_current(&self.key) {
            true => Ok(fetched),
            false => Err(NoToken::Changed),
        });
        let outcome = self.vault.tokens.settle(&self.key, result, Instant::now());
        self.answer.send_replace(Some(outcome));
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        if !self.settled {
            self.settle(Err(NoToken::NoAnswer));
        }
    }
}

pub(super) async fn outcome(mut waiting: Waiting) -> Outcome {
    match waiting.wait_for(Option::is_some).await {
        Ok(outcome) => outcome.clone().unwrap_or(Err(NoToken::NoAnswer)),
        Err(_) => Err(NoToken::NoAnswer),
    }
}

/// A secret with a token type that a skill's host HTTP tool will send. No value was read.
pub struct HostCallToken {
    row: StoredRow,
}

impl HostCallToken {
    pub fn name(&self) -> &str {
        &self.row.meta.binding_id
    }

    /// The hosts it is pinned to. Empty: none.
    pub fn allowed_destinations(&self) -> &[String] {
        &self.row.meta.allowed_destinations
    }
}

impl SecretsVault {
    fn is_current(&self, key: &TokenKey) -> bool {
        let scope = SecretScope::parse(key.scope).unwrap_or(SecretScope::Org);
        self.store
            .load_host_secret_with_metadata(scope, &key.owner, &key.name)
            .is_ok_and(|(_, nonce, _)| nonce == key.nonce)
    }

    /// The token of `row`. `asked` runs when this call causes a token request, which is a use of
    /// the secret. The request goes on in a thread of its own, also when nobody waits any more.
    pub(super) fn token_of(
        &self,
        row: &StoredRow,
        asked: impl FnOnce(),
    ) -> Result<Waiting, Outcome> {
        let key = TokenKey::of(row);
        let (answer, waiting, form_first) = match self.tokens.claim(&key, Instant::now()) {
            Claim::Ready(outcome) => return Err(outcome),
            Claim::Wait(waiting) => return Ok(waiting),
            Claim::Ask {
                answer,
                waiting,
                form_first,
            } => (answer, waiting, form_first),
        };
        let mut request = Request {
            vault: self.clone(),
            key,
            answer,
            settled: false,
        };
        let (Some(auth), Ok(value)) = (row.meta.auth.clone(), self.open_row(row)) else {
            request.settle(Err(NoToken::Unusable));
            return Ok(waiting);
        };
        let _ = self.touch_row(row);
        asked();
        // If the thread can't start, dropping `request` settles it.
        let _ = std::thread::Builder::new()
            .name("token-request".into())
            .spawn(move || request.settle(fetch(&auth, &value, form_first)));
        Ok(waiting)
    }

    /// The token of the row that a caller's request uses now. See
    /// [`vam_network::SecretProvider::token`]; `row` was judged already.
    pub(super) fn wait_for_token(
        self: &Arc<Self>,
        row: StoredRow,
        caller_user_id: Option<String>,
        asked: impl FnOnce(),
    ) -> TokenWait {
        let name = row.meta.binding_id.clone();
        let refused = move |why: NoToken| VamNetworkError::EgressForbidden {
            reason: why.text(&name),
        };
        let waiting = match self.token_of(&row, asked) {
            Ok(waiting) => waiting,
            Err(ready) => return Box::pin(async move { ready.map_err(refused) }),
        };
        let vault = Arc::clone(self);
        Box::pin(async move {
            let token = outcome(waiting).await.map_err(&refused)?;
            // Another row may be in use by now: the caller's own, saved while the token was
            // fetched for the company's.
            let now = vault.row_in_use(caller_user_id.as_deref(), &row.meta.binding_id);
            match now {
                Ok(now) if TokenKey::of(&now) == TokenKey::of(&row) => Ok(token),
                _ => Err(refused(NoToken::Changed)),
            }
        })
    }

    /// The secret a host HTTP tool would send, if its key type sends a token. Nothing is decrypted.
    pub fn token_secret_for_host_call(
        &self,
        caller_user_id: &str,
        binding_id: &str,
    ) -> Option<HostCallToken> {
        let caller = Some(caller_user_id).filter(|caller| !caller.is_empty());
        let row = self.row_in_use(caller, binding_id).ok()?;
        let sends_token = row.meta.kind != SecretKind::Connection
            && row.meta.auth.as_ref().is_some_and(SecretAuth::is_token);
        sends_token.then_some(HostCallToken { row })
    }

    /// The token itself, for a caller in `session_id` that isn't async. The error is the text for
    /// the agent.
    pub fn token_for_host_call(
        &self,
        secret: &HostCallToken,
        session_id: &str,
    ) -> Result<SecretToken, String> {
        let asked = || note_secret_use(&self.store, session_id, secret.name(), "token_request");
        let result = match self.token_of(&secret.row, asked) {
            Err(ready) => ready,
            // A thread of its own, because the caller's may belong to a runtime.
            Ok(waiting) => std::thread::spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .build()
                    .map_or(Err(NoToken::NoAnswer), |rt| rt.block_on(outcome(waiting)))
            })
            .join()
            .unwrap_or(Err(NoToken::NoAnswer)),
        };
        result.map_err(|why| why.text(&secret.row.meta.binding_id))
    }

    /// The service answered 401 to a call with this token.
    pub fn token_was_refused(&self, token: &SecretToken) {
        self.tokens.refused(token, Instant::now());
    }
}

/// Refuses a key file whose key can't sign (KT-R201). The message never repeats any of it.
pub(super) fn check_key_file(value: &str) -> Result<(), String> {
    signing_key(&GoogleKeyFile::parse(value)?).map(|_| ())
}

fn signing_key(file: &GoogleKeyFile) -> Result<ring::signature::RsaKeyPair, String> {
    let wrong =
        || "value: `private_key` in the key file must be an RSA key of 2048, 3072 or 4096 bits";
    let der = base64::engine::general_purpose::STANDARD
        .decode(file.key_text())
        .map_err(|_| wrong())?;
    let key = ring::signature::RsaKeyPair::from_pkcs8(&der).map_err(|_| wrong())?;
    match key.public().modulus_len() {
        256 | 384 | 512 => Ok(key),
        _ => Err(wrong().into()),
    }
}

/// The signed request for a Google token (RFC 7523), issued at `now` (Unix seconds).
fn signed_assertion(file: &GoogleKeyFile, scopes: &[String], now: u64) -> Result<String, NoToken> {
    let key = signing_key(file).map_err(|_| NoToken::Unusable)?;
    let mut header = serde_json::json!({ "alg": "RS256", "typ": "JWT" });
    if let Some(id) = &file.private_key_id {
        header["kid"] = serde_json::json!(id);
    }
    let issued = now.saturating_sub(10);
    let claims = serde_json::json!({
        "iss": file.client_email,
        "scope": scopes.join(" "),
        "aud": GOOGLE_TOKEN_URL,
        "iat": issued,
        "exp": issued + 3600,
    });
    let base64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let signed = format!(
        "{}.{}",
        base64.encode(header.to_string()),
        base64.encode(claims.to_string())
    );
    let mut signature = vec![0; key.public().modulus_len()];
    key.sign(
        &ring::signature::RSA_PKCS1_SHA256,
        &ring::rand::SystemRandom::new(),
        signed.as_bytes(),
        &mut signature,
    )
    .map_err(|_| NoToken::Unusable)?;
    Ok(format!("{signed}.{}", base64.encode(signature)))
}

/// One token request, or the two ways of one for a client secret.
fn fetch(auth: &SecretAuth, value: &SecretString, form_first: bool) -> Result<Fetched, NoToken> {
    let value = value.expose_secret();
    let end = Instant::now() + TIME_IN_ALL;
    let (mut fetched, used_form) = match auth {
        SecretAuth::ClientCredentials {
            client_id,
            token_url,
            scopes,
        } => {
            let address = token_url.clone();
            let (client, url) = in_time(end, move || client_for(&address, &SystemResolver))
                .unwrap_or(Err(NoToken::NoAnswer))?;
            let scope = scopes.join(" ");
            let ask = |in_form: bool| {
                let mut form = vec![("grant_type", "client_credentials")];
                if !scope.is_empty() {
                    form.push(("scope", &scope));
                }
                if in_form {
                    form.push(("client_id", client_id));
                    form.push(("client_secret", value));
                }
                let login = (!in_form).then_some((client_id.as_str(), value.as_str()));
                post(&client, &url, &form, login, end)
            };
            client_token(form_first, ask)?
        }
        SecretAuth::GoogleServiceAccount { scopes } => {
            let file = GoogleKeyFile::parse(value).map_err(|_| NoToken::Unusable)?;
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_secs());
            let assertion = signed_assertion(&file, scopes, now)?;
            let (client, url) = in_time(end, || client_for(GOOGLE_TOKEN_URL, &SystemResolver))
                .unwrap_or(Err(NoToken::NoAnswer))?;
            let form = [("grant_type", GOOGLE_GRANT), ("assertion", &assertion)];
            let fetched = post(&client, &url, &form, None, end).map_err(|failed| match failed {
                Failed::Refused(refusal) => reason(refusal, NoToken::Google),
                Failed::Other(why) => why,
            })?;
            (fetched, false)
        }
        _ => return Err(NoToken::Unusable),
    };
    fetched.used_form = used_form;
    fetched.made_with = SecretAuth::hidden_texts(Some(auth), value)
        .into_iter()
        .map(SecretString::new)
        .collect();
    Ok(fetched)
}

/// Asks with the client secret in the header and, after a 400 or 401, once more in the form, or
/// the other way round when the form worked before (KT-R211). `ask` gets whether to use the form.
fn client_token(
    form_first: bool,
    ask: impl Fn(bool) -> Result<Fetched, Failed>,
) -> Result<(Fetched, bool), NoToken> {
    let first = match ask(form_first) {
        Ok(fetched) => return Ok((fetched, form_first)),
        Err(Failed::Other(why)) => return Err(why),
        Err(Failed::Refused(first)) => first,
    };
    let another_way = matches!(first.status, 400 | 401) && first.code != Some("invalid_scope");
    if !another_way {
        return Err(reason(first, NoToken::Client));
    }
    match ask(!form_first) {
        Ok(fetched) => Ok((fetched, !form_first)),
        Err(Failed::Other(why)) => Err(why),
        Err(Failed::Refused(second)) => {
            let told =
                if second.code != Some("invalid_scope") && first.code == Some("invalid_client") {
                    first
                } else {
                    second
                };
            Err(reason(told, NoToken::Client))
        }
    }
}

/// The reason for a refusal; `credentials` is the one for a 400 or 401.
fn reason(refusal: Refusal, credentials: fn(Refusal) -> NoToken) -> NoToken {
    match refusal {
        Refusal {
            code: Some("invalid_scope"),
            ..
        } => NoToken::Scopes,
        Refusal {
            status: 400 | 401, ..
        } => credentials(refusal),
        _ => NoToken::Address(refusal),
    }
}

enum Failed {
    Refused(Refusal),
    Other(NoToken),
}

/// A client that reaches only the public host of `token_url`: https, the checked address pinned,
/// no proxy and no redirect (KT-R213).
fn client_for(token_url: &str, resolver: &dyn HostResolver) -> Result<(Client, Url), NoToken> {
    if let Some(mapped) = mapped_loopback(token_url) {
        let client = client_builder().build().map_err(|_| NoToken::NoAnswer)?;
        return Ok((client, mapped));
    }
    let url = vam_spec::secret_auth::check_endpoint(token_url).map_err(|_| NoToken::NotPublic)?;
    let host = url.host_str().unwrap_or_default().to_string();
    let pinned = PinnedUrl::validate_and_pin_with_policy(
        url.as_str(),
        &[host],
        resolver,
        &is_restricted_ip_strict,
    )
    .map_err(|e| match e {
        PinError::Rejected(_) => NoToken::NotPublic,
        PinError::Resolution(_) => NoToken::NoAnswer,
    })?;
    let client = pinned
        .apply_to_client_builder(client_builder())
        .build()
        .map_err(|_| NoToken::NoAnswer)?;
    Ok((client, pinned.final_url))
}

/// The time to get a token in all: the address lookup and both ways of KT-R211. The client's own limit starts again at every part of an
/// answer, so an address that answers a byte at a time would never end.
const TIME_IN_ALL: Duration = Duration::from_secs(10);

/// What `work` gives, or `None` if it isn't done by `end`. It then ends unseen.
fn in_time<T: Send + 'static>(
    end: Instant,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tell, answer) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("token-request-io".into())
        .spawn(move || tell.send(work()))
        .ok()?;
    answer
        .recv_timeout(end.saturating_duration_since(Instant::now()))
        .ok()
}

fn post(
    client: &Client,
    url: &Url,
    form: &[(&str, &str)],
    login: Option<(&str, &str)>,
    end: Instant,
) -> Result<Fetched, Failed> {
    let request = client
        .post(url.clone())
        .header(reqwest::header::ACCEPT, "application/json")
        .form(form);
    let request = with_basic_client_auth(request, login);
    in_time(end, move || answer_of(request)).unwrap_or(Err(Failed::Other(NoToken::NoAnswer)))
}

fn answer_of(request: reqwest::blocking::RequestBuilder) -> Result<Fetched, Failed> {
    let sent = Instant::now();
    let response = request
        .send()
        .map_err(|_| Failed::Other(NoToken::NoAnswer))?;
    let status = response.status().as_u16();
    if !response.status().is_success() {
        return Err(match status {
            408 | 500..=599 => Failed::Other(NoToken::NoAnswer),
            429 => Failed::Other(NoToken::Busy),
            _ => Failed::Refused(Refusal {
                status,
                code: read_answer(response, sent)
                    .ok()
                    .and_then(|body| known_code(&body)),
            }),
        });
    }
    let body = read_answer(response, sent).map_err(Failed::Other)?;
    let (token, life) = usable_token(&body).ok_or(Failed::Other(NoToken::Unusable))?;
    Ok(Fetched {
        token,
        made_with: Vec::new(),
        life,
        sent,
        used_form: false,
    })
}

/// The body, up to the limit. It stops reading when the time since `sent` is over.
fn read_answer(mut response: Response, sent: Instant) -> Result<Vec<u8>, NoToken> {
    let mut body = Vec::new();
    let mut part = [0; 4096];
    while sent.elapsed() < TIME_IN_ALL {
        match response.read(&mut part) {
            Ok(0) => return Ok(body),
            Ok(length) => body.extend_from_slice(&part[..length]),
            Err(_) => return Err(NoToken::NoAnswer),
        }
        if body.len() as u64 > MAX_ANSWER {
            return Err(NoToken::Unusable);
        }
    }
    Err(NoToken::NoAnswer)
}

fn known_code(body: &[u8]) -> Option<&'static str> {
    let answer: serde_json::Value = serde_json::from_slice(body).ok()?;
    let code = answer.get("error")?.as_str()?;
    KNOWN_OAUTH_ERRORS
        .iter()
        .copied()
        .find(|known| *known == code)
}

/// The token of a 2xx answer and its life (KT-R214, KT-R215). All else in it is ignored.
fn usable_token(body: &[u8]) -> Option<(SecretString, Duration)> {
    let answer: serde_json::Value = serde_json::from_slice(body).ok()?;
    let answer = answer.as_object()?;
    let token = answer.get("access_token")?.as_str()?;
    let printable = token.bytes().all(|b| (0x21..=0x7e).contains(&b));
    if !(16..=16_384).contains(&token.len()) || !printable {
        return None;
    }
    match answer.get("token_type") {
        None | Some(serde_json::Value::Null) => {}
        Some(kind) if kind.as_str()?.eq_ignore_ascii_case("bearer") => {}
        Some(_) => return None,
    }
    let life = answer
        .get("expires_in")
        .and_then(|life| life.as_u64().or_else(|| life.as_str()?.parse().ok()))
        .filter(|seconds| *seconds > 0)
        .map_or(UNKNOWN_LIFE, Duration::from_secs)
        .min(MAX_LIFE);
    Some((SecretString::new(token.to_string()), life))
}

#[cfg(test)]
#[path = "token_tests.rs"]
pub(crate) mod tests;
