use secrecy::ExposeSecret;
use std::collections::HashMap;
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;
use vam_security::secret_forms::SecretRedactor;
use vam_security::tls_roots::BundledRoots;
use vam_spec::secret_auth::SecretAuth;

use crate::host_tools::{HostToolAdapter, HostToolContext, HostToolOutput};
use crate::secrets::HostCallToken;
use crate::ssrf_guard::PinnedUrl;
use prost_types::Struct;

/// Helper to get a string field from a prost Struct.
fn get_string_field(s: &Struct, key: &str) -> Option<String> {
    s.fields.get(key).and_then(|v| {
        if let Some(prost_types::value::Kind::StringValue(ref sv)) = v.kind {
            Some(sv.clone())
        } else {
            None
        }
    })
}

/// Helper to get an integer field from a prost Struct.
fn get_int_field(s: &Struct, key: &str) -> Option<i64> {
    s.fields.get(key).and_then(|v| {
        if let Some(prost_types::value::Kind::NumberValue(ref nv)) = v.kind {
            Some(*nv as i64)
        } else {
            None
        }
    })
}

/// Helper to get header map from a prost Struct.
fn get_headers_field(s: &Struct, key: &str) -> Option<HashMap<String, String>> {
    s.fields.get(key).and_then(|v| {
        if let Some(prost_types::value::Kind::StructValue(ref sv)) = v.kind {
            let mut headers = HashMap::new();
            for (hk, hv) in &sv.fields {
                if let Some(prost_types::value::Kind::StringValue(ref hvv)) = hv.kind {
                    headers.insert(hk.clone(), hvv.clone());
                }
            }
            Some(headers)
        } else {
            None
        }
    })
}

/// Puts `line` in the header `name`, in place of every header of that name.
fn put_header(headers: &mut HashMap<String, String>, name: String, line: String) {
    headers.retain(|sent, _| !sent.trim().eq_ignore_ascii_case(&name));
    headers.insert(name, line);
}

/// A secret with a key type, which says the header and the form.
struct TypedAuth {
    name: String,
    auth: SecretAuth,
    value: secrecy::SecretString,
}

impl TypedAuth {
    /// Puts the secret into the finished request, or signs the request with it. Before a signature
    /// a JSON body is written out, so that the signed bytes are the ones that leave.
    fn put(
        &self,
        signatures: &vam_network::SignatureMemory,
        method: &str,
        url: &mut String,
        headers: &mut HashMap<String, String>,
        body: &mut Option<String>,
        json: &mut Option<serde_json::Value>,
    ) -> Result<(), String> {
        let value = self.value.expose_secret();
        if let Some((name, line)) = vam_network::auth_header(&self.auth, value) {
            put_header(headers, name, line);
            return Ok(());
        }
        if let (None, Some(json)) = (&*body, json.take()) {
            *body = Some(json.to_string());
            if !headers
                .keys()
                .any(|name| name.trim().eq_ignore_ascii_case("content-type"))
            {
                put_header(headers, "Content-Type".into(), "application/json".into());
            }
        }
        let mut request = vam_spec::v1::EgressRequest {
            method: method.to_string(),
            url: std::mem::take(url),
            headers: std::mem::take(headers),
            body: body.clone().unwrap_or_default().into_bytes(),
        };
        let now = std::time::SystemTime::now();
        let signature = vam_network::sign_aws(&mut request, &[], &self.auth, value, now)
            .map_err(|refusal| refusal.to_string())?;
        signatures.remember(&self.name, signature);
        *url = request.url;
        *headers = request.headers;
        Ok(())
    }

    /// What the service may repeat and the redaction of every tool result doesn't know: the `Basic`
    /// pair (a short password stays inside its base64 text) and the last signatures.
    fn redactor(&self, signatures: &vam_network::SignatureMemory) -> Option<SecretRedactor> {
        match &self.auth {
            SecretAuth::Basic { username } => {
                let value = self.value.expose_secret();
                Some(SecretRedactor::for_basic(username, value, "***"))
            }
            SecretAuth::Aws { .. } => signatures.redactor(&self.name, "***"),
            SecretAuth::Bearer | SecretAuth::Header { .. } => None,
            // Never here: the token is sent, see `token_secret`.
            SecretAuth::ClientCredentials { .. } | SecretAuth::GoogleServiceAccount { .. } => None,
        }
    }
}

fn hides(secret: &str) -> SecretRedactor {
    SecretRedactor::new(&[secret])
}

/// The outcome of a call without what `redactor` knows.
fn redacted(
    outcome: Result<HostToolOutput, String>,
    redactor: &SecretRedactor,
) -> Result<HostToolOutput, String> {
    let clean = |text: String| redactor.redact_str(&text).into_owned();
    match outcome {
        Ok(output) => Ok(HostToolOutput {
            text: clean(output.text),
            ..output
        }),
        Err(error) => Err(clean(error)),
    }
}

/// What an answer to a call that sends a secret is cleaned with before the agent's part is cut out
/// of it (KT-R346). Everything else is cleaned later, in the text of the outcome.
struct AnswerCleaner {
    asked: vam_network::AskedAnswer,
    redactors: Vec<SecretRedactor>,
}

impl AnswerCleaner {
    fn clean(&self, answer: vam_spec::v1::EgressResponse) -> vam_spec::v1::EgressResponse {
        self.asked.clean(answer, |answer| {
            for redactor in &self.redactors {
                vam_network::redact_answer(answer, redactor);
            }
        })
    }
}

fn known_method(method: &str) -> Result<reqwest::Method, String> {
    use reqwest::Method;
    match method.to_uppercase().as_str() {
        "GET" => Ok(Method::GET),
        "HEAD" => Ok(Method::HEAD),
        "POST" => Ok(Method::POST),
        "PUT" => Ok(Method::PUT),
        "PATCH" => Ok(Method::PATCH),
        "DELETE" => Ok(Method::DELETE),
        _ => Err(format!("Unsupported HTTP method: {method}")),
    }
}

/// Core HTTP client invocation executed inside a dedicated OS thread.
#[allow(clippy::too_many_arguments)] // flat parameter list is the established call shape; a params struct would change callers
fn execute_http_request(
    method: &str,
    target_url: &str,
    headers: HashMap<String, String>,
    body_str: Option<String>,
    json_val: Option<serde_json::Value>,
    allowlist: Vec<String>,
    auth_header_val: Option<String>,
    timeout_ms: u64,
    cleaner: Option<AnswerCleaner>,
) -> Result<HostToolOutput, String> {
    // 1. SSRF validate and pin URL
    let pinned = PinnedUrl::validate_and_pin(target_url, &allowlist)?;
    let method = known_method(method)?;

    // 2. Build reqwest blocking client
    let mut builder = reqwest::blocking::Client::builder()
        .bundled_roots()
        .timeout(Duration::from_millis(timeout_ms))
        .connect_timeout(Duration::from_millis(5000))
        .redirect(reqwest::redirect::Policy::none()); // Do not follow redirects by default to prevent SSRF bypass

    builder = pinned.apply_to_client_builder(builder);

    let client = builder
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {}", e))?;

    // 3. Construct request
    let mut req_builder = client.request(method, pinned.final_url.as_str());

    // Apply custom headers
    for (k, v) in headers {
        req_builder = req_builder.header(&k, &v);
    }

    // Apply authorization if retrieved from secrets
    if let Some(auth_val) = auth_header_val {
        req_builder = req_builder.header("Authorization", auth_val);
    }

    // Apply body or JSON
    if let Some(ref b) = body_str {
        req_builder = req_builder.body(b.clone());
    } else if let Some(ref j) = json_val {
        req_builder = req_builder.json(j);
    }

    // 4. Send request
    let response = req_builder
        .send()
        .map_err(|e| format!("HTTP request failed: {}", e))?;

    outcome_of(response, cleaner)
}

/// What the agent gets of an answer.
fn outcome_of(
    response: reqwest::blocking::Response,
    cleaner: Option<AnswerCleaner>,
) -> Result<HostToolOutput, String> {
    let mut status = response.status();
    let unread = |e: reqwest::Error| format!("Failed to read HTTP response body: {e}");
    let text = match cleaner {
        None => response.text().map_err(unread)?,
        Some(cleaner) => {
            let headers = response
                .headers()
                .iter()
                .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.into())))
                .collect::<HashMap<String, String>>();
            let answer = cleaner.clean(vam_spec::v1::EgressResponse {
                status_code: u32::from(status.as_u16()),
                headers,
                body: response.bytes().map_err(unread)?.to_vec(),
                error: None,
            });
            let mut cleaned = axum::http::Response::builder()
                .status(u16::try_from(answer.status_code).unwrap_or(502));
            if let Some(kind) = answer.headers.get("content-type") {
                cleaned = cleaned.header("content-type", kind);
            }
            let cleaned = cleaned
                .body(answer.body)
                .map_err(|e| format!("Failed to read HTTP response body: {e}"))?;
            status = cleaned.status();
            // Reads the text in the charset that the service named, as above.
            reqwest::blocking::Response::from(cleaned)
                .text()
                .map_err(unread)?
        }
    };

    // Format final response info
    let output_text = format!(
        "HTTP/1.1 {} {}\n\n{}",
        status.as_u16(),
        status.canonical_reason().unwrap_or(""),
        text
    );

    Ok(HostToolOutput {
        text: output_text,
        artifact: None,
    })
}

/// `execute_http_request`, or a stand-in for it in a test.
type SendRequest = fn(
    &str,
    &str,
    HashMap<String, String>,
    Option<String>,
    Option<serde_json::Value>,
    Vec<String>,
    Option<String>,
    u64,
    Option<AnswerCleaner>,
) -> Result<HostToolOutput, String>;

/// Helper to execute the thread-bounded request with a timeout backstop.
fn invoke_with_thread_boundary(
    _method: &str,
    ctx: &HostToolContext<'_>,
    default_method: &str,
) -> Result<HostToolOutput, String> {
    let admit = |url: &str, allowed: &[String]| PinnedUrl::validate_and_pin(url, allowed).map(drop);
    invoke_with(ctx, default_method, admit, execute_http_request)
}

fn invoke_with(
    ctx: &HostToolContext<'_>,
    default_method: &str,
    admit: impl Fn(&str, &[String]) -> Result<(), String>,
    send: SendRequest,
) -> Result<HostToolOutput, String> {
    let raw_url = get_string_field(ctx.args, "url")
        .ok_or_else(|| "Missing required argument 'url'".to_string())?;

    // Resolve base-url from secrets if URL is relative
    let mut target_url = raw_url.clone();
    let mut base_url_val = None;
    let mut auth_header_val = None;
    let mut typed_auth: Option<TypedAuth> = None;
    // A secret whose key type sends a short-lived token. VAM gets it after the website check.
    let mut token_secret: Option<HostCallToken> = None;

    // The pinned destinations of each secret that will be sent, checked against the host the
    // request goes to once the URL is final.
    let mut base_url_pins: Option<(String, Vec<String>)> = None;
    let mut auth_header_pins: Option<(String, Vec<String>)> = None;

    if let Some(vault) = ctx.vault {
        for requirement in ctx.required_secrets {
            let secret_name = requirement.name.as_str();
            let is_base = secret_name.ends_with("base-url");
            let is_auth = secret_name.ends_with("auth-header");
            if !is_base && !is_auth {
                continue;
            }
            // The value of a token type is no address either: the read below refuses it.
            let token = (!is_base)
                .then(|| vault.token_secret_for_host_call(ctx.caller_user_id, secret_name))
                .flatten();
            if let Some(secret) = token {
                auth_header_val = None;
                typed_auth = None;
                let pins = secret.allowed_destinations().to_vec();
                auth_header_pins = Some((secret_name.to_string(), pins));
                token_secret = Some(secret);
                continue;
            }
            // A missing secret is skipped, as before. An MCP connection credential is refused
            // outright: a skill must not be able to name one.
            let found =
                vault.decrypt_secret_for_host_call(ctx.caller_user_id, secret_name, is_base);
            let found = match found {
                Ok(found) => found,
                Err(crate::error::OrchestratorError::PermissionDenied(message)) => {
                    return Err(format!("secret_not_permitted: {message}"));
                }
                Err(_) => continue,
            };
            let pins = (secret_name.to_string(), found.allowed_destinations);
            match found.auth {
                None if is_base => {
                    base_url_val = Some(found.value.expose_secret().clone());
                    base_url_pins = Some(pins);
                }
                None => {
                    auth_header_val = Some(found.value.expose_secret().clone());
                    typed_auth = None;
                    token_secret = None;
                    auth_header_pins = Some(pins);
                }
                // The key type says a header, so the value is never an address.
                Some(_) if is_base => {}
                Some(auth) => {
                    auth_header_val = None;
                    typed_auth = Some(TypedAuth {
                        name: secret_name.to_string(),
                        auth,
                        value: found.value,
                    });
                    token_secret = None;
                    auth_header_pins = Some(pins);
                }
            }
        }
    }

    if target_url.starts_with('/') {
        if let Some(ref base) = base_url_val {
            let base_trimmed = base.trim_end_matches('/');
            target_url = format!("{}{}", base_trimmed, target_url);
        } else {
            return Err("URL is relative but no 'base-url' secret is provided".to_string());
        }
    } else {
        // An absolute URL does not use the base URL, so it is not sent anywhere.
        base_url_pins = None;
    }

    // A secret goes only to a host it is pinned to. The Authorization value is sent to
    // whatever host the (skill-configured) allowlist lets the request reach, so the row's own
    // destinations decide. An empty list pins nothing, so it allows nothing. A base URL with
    // no destinations is pinned to the host its own value names.
    if base_url_pins.is_some() || auth_header_pins.is_some() {
        let url = url::Url::parse(&target_url).ok();
        let host = url
            .as_ref()
            .and_then(|u| u.host_str().map(str::to_string))
            .ok_or_else(|| "URL has no host".to_string())?;
        if let Some((name, mut pins)) = base_url_pins {
            if pins.is_empty() {
                pins = base_url_val
                    .as_deref()
                    .and_then(crate::secrets::host_from_url_secret)
                    .into_iter()
                    .collect();
            }
            if !crate::secrets::destination_allows_host(&pins, &host) {
                return Err(format!(
                    "secret_not_permitted: secret '{name}' is not pinned to host '{host}'"
                ));
            }
        }
        if let Some((name, pins)) = auth_header_pins {
            if !crate::secrets::destination_allows_host(&pins, &host) {
                return Err(format!(
                    "secret_not_permitted: secret '{name}' is not pinned to host '{host}'; \
                     pin it with --allowed-destination"
                ));
            }
            let typed = typed_auth.is_some() || token_secret.is_some();
            if typed && url.is_some_and(|u| u.scheme() != "https") {
                return Err(format!(
                    "secret_not_permitted: secret '{name}' is sent only over https"
                ));
            }
        }
    }

    let config_allowlist = ctx.config.get("allowlist").cloned().unwrap_or_default();
    let allowlist: Vec<String> = config_allowlist
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let method_to_use =
        get_string_field(ctx.args, "method").unwrap_or_else(|| default_method.to_string());
    let mut headers = get_headers_field(ctx.args, "headers").unwrap_or_default();

    // The token request comes after every check of the call itself, also those that the send repeats.
    if token_secret.is_some() {
        admit(&target_url, &allowlist)?;
        known_method(&method_to_use)?;
        for (name, value) in &headers {
            let sendable = reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_ok()
                && reqwest::header::HeaderValue::from_str(value).is_ok();
            if !sendable {
                return Err(format!("Header can't be sent: {name:?}"));
            }
        }
    }
    let token = match (&token_secret, ctx.vault) {
        (Some(secret), Some(vault)) => Some(vault.token_for_host_call(secret, ctx.session_id)?),
        _ => None,
    };

    // The journal's key goes to the API only when the manifest says the API honours one.
    if let (Some(name), Some(key)) = (
        ctx.config
            .get("idempotency_header")
            .filter(|n| !n.trim().is_empty()),
        ctx.idempotency_key,
    ) {
        headers.insert(name.trim().to_string(), key.to_string());
    }
    if let (Some(token), Some(secret), Some(vault)) = (&token, &token_secret, ctx.vault) {
        vault.sent_tokens().remember(secret.name(), token);
        let value = token.value.expose_secret();
        if let Some((name, line)) = vam_network::auth_header(&SecretAuth::Bearer, value) {
            put_header(&mut headers, name, line);
        }
    }
    let mut body_str = get_string_field(ctx.args, "body");

    let mut json_val = json_body(ctx.args);

    // A tool's result is text, so a packed answer would be unreadable.
    let sends_secret = typed_auth.is_some()
        || token.is_some()
        || auth_header_val.is_some()
        || base_url_val.is_some() && raw_url.starts_with('/');
    let asked = sends_secret.then(|| {
        let asked = vam_network::AskedAnswer::prepare(&method_to_use, &mut headers, &[]);
        put_header(&mut headers, "Accept-Encoding".into(), "identity".into());
        asked
    });

    // Last, because a signature covers the finished request.
    let mut redactor = None;
    if let (Some(typed), Some(vault)) = (&typed_auth, ctx.vault) {
        typed.put(
            vault.signatures(),
            &method_to_use,
            &mut target_url,
            &mut headers,
            &mut body_str,
            &mut json_val,
        )?;
        redactor = typed.redactor(vault.signatures());
    }

    let cleaner = asked.map(|asked| {
        let older = [&auth_header_val, &base_url_val];
        let mut redactors: Vec<_> = older.into_iter().flatten().map(|v| hides(v)).collect();
        redactors.extend(typed_auth.iter().map(|t| hides(t.value.expose_secret())));
        if let (Some(typed), Some(vault)) = (&typed_auth, ctx.vault) {
            redactors.extend(typed.redactor(vault.signatures()));
        }
        if let Some(vault) = ctx.vault {
            redactors.extend(vault.sent_tokens().redactors(|_| "***".to_string()));
        }
        // The service may repeat another secret of this tool. Of a part, only this look sees it whole.
        let others = crate::host_tools::collect_secret_values(
            ctx.vault,
            ctx.caller_user_id,
            ctx.required_secrets,
        );
        redactors.push(SecretRedactor::new(&others));
        AnswerCleaner { asked, redactors }
    });

    let timeout_ms = get_int_field(ctx.args, "timeout_ms")
        .map(|v| v as u64)
        .unwrap_or(ctx.timeout_ms);

    // Run on a separate thread to avoid blocking the Tokio runtime
    let (tx, rx) = channel();
    let method_thread = method_to_use.clone();

    thread::spawn(move || {
        let res = send(
            &method_thread,
            &target_url,
            headers,
            body_str,
            json_val,
            allowlist,
            auth_header_val,
            timeout_ms,
            cleaner,
        );
        let _ = tx.send(res);
    });

    // Add extra padding to timeout to let the thread terminate or fail first
    let select_timeout = Duration::from_millis(timeout_ms + 1000);
    let outcome = match rx.recv_timeout(select_timeout) {
        Ok(res) => res,
        Err(_) => Err("SSRF/HTTP Execution Thread Timed Out".to_string()),
    };
    if let (Some(token), Some(vault)) = (&token, ctx.vault) {
        let unauthorized = |answer: &HostToolOutput| answer.text.starts_with("HTTP/1.1 401 ");
        if outcome.as_ref().is_ok_and(unauthorized) {
            vault.token_was_refused(token);
        }
    }
    // An answer may repeat an earlier token of this session, also to a call without a secret.
    let clean = |text: String| match ctx.vault {
        Some(vault) => vault.sent_tokens().redact_str(text),
        None => text,
    };
    let outcome = match outcome {
        Ok(output) => Ok(HostToolOutput {
            text: clean(output.text),
            ..output
        }),
        Err(error) => Err(clean(error)),
    };
    match &redactor {
        Some(redactor) => redacted(outcome, redactor),
        None => outcome,
    }
}

/// The JSON body of the request, with whole numbers written as the model wrote them (TU-R327).
fn json_body(args: &Struct) -> Option<serde_json::Value> {
    match args.fields.get("json")?.kind.as_ref()? {
        prost_types::value::Kind::StructValue(body) => Some(vam_spec::whole_numbers::restored(
            prost_struct_to_json(body),
        )),
        _ => None,
    }
}

/// Helper to convert prost Struct to serde_json::Value
fn prost_struct_to_json(s: &Struct) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for (k, v) in &s.fields {
        if let Some(ref kind) = v.kind {
            let val = match kind {
                prost_types::value::Kind::NullValue(_) => serde_json::Value::Null,
                prost_types::value::Kind::NumberValue(n) => {
                    if let Some(num) = serde_json::Number::from_f64(*n) {
                        serde_json::Value::Number(num)
                    } else {
                        serde_json::Value::Null
                    }
                }
                prost_types::value::Kind::StringValue(s) => serde_json::Value::String(s.clone()),
                prost_types::value::Kind::BoolValue(b) => serde_json::Value::Bool(*b),
                prost_types::value::Kind::StructValue(st) => prost_struct_to_json(st),
                prost_types::value::Kind::ListValue(lv) => {
                    let items: Vec<serde_json::Value> = lv
                        .values
                        .iter()
                        .map(|item| {
                            if let Some(ref k) = item.kind {
                                match k {
                                    prost_types::value::Kind::NullValue(_) => {
                                        serde_json::Value::Null
                                    }
                                    prost_types::value::Kind::NumberValue(n) => {
                                        if let Some(num) = serde_json::Number::from_f64(*n) {
                                            serde_json::Value::Number(num)
                                        } else {
                                            serde_json::Value::Null
                                        }
                                    }
                                    prost_types::value::Kind::StringValue(s) => {
                                        serde_json::Value::String(s.clone())
                                    }
                                    prost_types::value::Kind::BoolValue(b) => {
                                        serde_json::Value::Bool(*b)
                                    }
                                    prost_types::value::Kind::StructValue(st) => {
                                        prost_struct_to_json(st)
                                    }
                                    _ => serde_json::Value::Null,
                                }
                            } else {
                                serde_json::Value::Null
                            }
                        })
                        .collect();
                    serde_json::Value::Array(items)
                }
            };
            map.insert(k.clone(), val);
        }
    }
    serde_json::Value::Object(map)
}

/// Read-Only HTTP GET/HEAD Adapter
pub struct HttpGetAdapter;

impl HostToolAdapter for HttpGetAdapter {
    fn adapter_id(&self) -> &str {
        "http_get"
    }

    fn returns_web_text(&self) -> bool {
        true
    }

    fn invoke(&self, ctx: &HostToolContext<'_>) -> Result<HostToolOutput, String> {
        invoke_with_thread_boundary("GET", ctx, "GET")
    }

    fn failure_is_definite(&self, error: &str) -> bool {
        http_failure_is_definite(error)
    }
}

/// Validation, URL admission and missing secrets fail before a request exists; a failed or timed
/// out send does not prove the request never arrived.
fn http_failure_is_definite(error: &str) -> bool {
    !(error.starts_with("HTTP request failed")
        || error.contains("Timed Out")
        || error.starts_with("Failed to read HTTP response body"))
}

/// Mutable HTTP POST/PUT/PATCH/DELETE Adapter
pub struct HttpWriteAdapter;

impl HostToolAdapter for HttpWriteAdapter {
    fn adapter_id(&self) -> &str {
        "http_write"
    }

    fn returns_web_text(&self) -> bool {
        true
    }

    fn invoke(&self, ctx: &HostToolContext<'_>) -> Result<HostToolOutput, String> {
        invoke_with_thread_boundary("POST", ctx, "POST")
    }

    fn failure_is_definite(&self, error: &str) -> bool {
        http_failure_is_definite(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_tools::HostToolContext;
    use prost_types::{value::Kind, Value};
    use std::collections::BTreeMap;

    /// TU-R327: 5 leaves VAM as 5, at any depth.
    #[test]
    fn a_web_call_sends_whole_numbers() {
        let json = serde_json::json!({
            "json": { "limit": 5.0, "ratio": 0.5, "zero": -0.0, "deep": [{ "page": 2.0 }] }
        });
        let args = vam_spec::harness::json_to_struct(&json).unwrap();
        assert_eq!(
            json_body(&args).unwrap(),
            serde_json::json!({ "limit": 5, "ratio": 0.5, "zero": 0, "deep": [{ "page": 2 }] })
        );
        let args = vam_spec::harness::json_to_struct(&serde_json::json!({ "json": "x" })).unwrap();
        assert!(json_body(&args).is_none());
    }

    #[test]
    fn test_prost_struct_to_json() {
        let mut fields = BTreeMap::new();
        fields.insert(
            "foo".to_string(),
            Value {
                kind: Some(Kind::StringValue("bar".to_string())),
            },
        );
        fields.insert(
            "num".to_string(),
            Value {
                kind: Some(Kind::NumberValue(42.0)),
            },
        );
        let prost_struct = Struct { fields };
        let json = prost_struct_to_json(&prost_struct);
        assert_eq!(json["foo"], "bar");
        assert_eq!(json["num"].as_f64(), Some(42.0));
    }

    #[test]
    fn test_http_get_missing_url() {
        let ctx = HostToolContext {
            session_id: "test",
            tool_name: "http_get",
            args: &Struct::default(),
            config: &HashMap::new(),
            required_secrets: &[],
            vault: None,
            caller_user_id: "",
            timeout_ms: 1000,
            idempotency_key: None,
        };

        let adapter = HttpGetAdapter;
        let res = adapter.invoke(&ctx);
        assert!(res.is_err());
        assert_eq!(res.unwrap_err(), "Missing required argument 'url'");
    }

    #[test]
    fn test_relative_url_without_base_url() {
        let mut fields = BTreeMap::new();
        fields.insert(
            "url".to_string(),
            Value {
                kind: Some(Kind::StringValue("/relative-path".to_string())),
            },
        );
        let args = Struct { fields };

        let ctx = HostToolContext {
            session_id: "test",
            tool_name: "http_get",
            args: &args,
            config: &HashMap::new(),
            required_secrets: &[],
            vault: None,
            caller_user_id: "",
            timeout_ms: 1000,
            idempotency_key: None,
        };

        let adapter = HttpGetAdapter;
        let res = adapter.invoke(&ctx);
        assert!(res.is_err());
        assert_eq!(
            res.unwrap_err(),
            "URL is relative but no 'base-url' secret is provided"
        );
    }

    // ---- secrets are sent only to hosts they are pinned to ---------------------------------

    use crate::secrets::{SecretKind, SecretsVault};
    use crate::workflow::SqliteWorkflowStore;
    use std::sync::Arc;

    fn vault() -> Arc<SecretsVault> {
        SecretsVault::for_tests(Arc::new(SqliteWorkflowStore::in_memory().unwrap()))
    }

    fn requirement(name: &str) -> vam_spec::v1::SecretRequirement {
        vam_spec::v1::SecretRequirement {
            name: name.to_string(),
            ..Default::default()
        }
    }

    /// Runs `http_get` for `url` with the named secrets required. The config has no allowlist,
    /// so a call that gets past the secret checks stops at URL admission with no network use.
    fn get(vault: &SecretsVault, url: &str, secrets: &[&str]) -> Result<HostToolOutput, String> {
        get_through(vault, url, secrets, execute_http_request)
    }

    /// As [`get`], with `send` in place of the request. The agent also sends its own
    /// `authorization` header.
    fn get_through(
        vault: &SecretsVault,
        url: &str,
        secrets: &[&str],
        send: SendRequest,
    ) -> Result<HostToolOutput, String> {
        let args = serde_json::json!({
            "url": url, "headers": { "authorization": "from the agent" }
        });
        call(vault, args, secrets, send)
    }

    fn call(
        vault: &SecretsVault,
        args: serde_json::Value,
        secrets: &[&str],
        send: SendRequest,
    ) -> Result<HostToolOutput, String> {
        let args = vam_spec::harness::json_to_struct(&args).unwrap();
        let required: Vec<_> = secrets.iter().map(|n| requirement(n)).collect();
        let ctx = HostToolContext {
            session_id: "test",
            tool_name: "http_get",
            args: &args,
            config: &HashMap::new(),
            required_secrets: &required,
            vault: Some(vault),
            caller_user_id: "",
            timeout_ms: 1000,
            idempotency_key: None,
        };
        invoke_with(&ctx, "GET", |_, _| Ok(()), send)
    }

    /// KT-R116.
    #[test]
    fn the_host_http_tool_uses_the_type() {
        let header = |name: &str, prefix: &str| SecretAuth::Header {
            name: name.into(),
            prefix: prefix.into(),
        };
        let basic = SecretAuth::Basic {
            username: "ada".into(),
        };
        for (auth, name, line) in [
            (SecretAuth::Bearer, "Authorization", "Bearer x7"),
            (header("X-Token", "Token "), "X-Token", "Token x7"),
            (basic.clone(), "Authorization", "Basic YWRhOng3"),
        ] {
            let mut headers = HashMap::from([
                (name.to_ascii_lowercase(), "from the agent".to_string()),
                (name.to_ascii_uppercase(), "again".to_string()),
                ("Accept".to_string(), "*/*".to_string()),
            ]);
            let (sent, value) = vam_network::auth_header(&auth, "x7").unwrap();
            put_header(&mut headers, sent, value);
            let expected = [(name, line), ("Accept", "*/*")]
                .map(|(name, value)| (name.to_string(), value.to_string()));
            assert_eq!(headers, HashMap::from(expected), "{auth:?}");
        }

        // The service repeats the pair, in an answer and in an error.
        let echo = "you are ada, you sent Basic YWRhOng3".to_string();
        let typed = TypedAuth {
            name: "bank/auth-header".into(),
            auth: basic.clone(),
            value: "x7".to_string().into(),
        };
        let redactor = typed.redactor(&Default::default()).unwrap();
        let answer = Ok(HostToolOutput {
            text: echo.clone(),
            artifact: None,
        });
        let answer = redacted(answer, &redactor).unwrap().text;
        let error = redacted(Err(echo), &redactor).err().unwrap();
        for text in [answer, error] {
            assert_eq!(text, "you are ada, you sent Basic ***");
        }

        let v = vault();
        for (name, auth) in [("bank/auth-header", &basic), ("bank/base-url", &basic)] {
            v.put(crate::secrets::NewSecret {
                binding_id: name,
                value: "https://api.bank.example",
                kind: Some(SecretKind::Egress),
                auth: Some(auth),
                allowed_destinations: &["api.bank.example".to_string()],
                idempotency_key: None,
                scope: crate::secrets::SecretScope::Org,
                owner_user_id: crate::secrets::ORG_OWNER_USER_ID,
            })
            .unwrap();
        }
        let auth_header: &[&str] = &["bank/auth-header"];
        // The whole call: the service sees one header in the type's form, repeats what it got in an
        // answer and in an error, and the agent reads neither the key nor the pair.
        let pair = vam_security::secret_forms::basic_pair("ada", "https://api.bank.example");
        let echo: SendRequest = |_, _, mut headers, _, _, _, older, _, _| {
            assert_eq!(
                headers.remove("Accept-Encoding").as_deref(),
                Some("identity")
            );
            assert_eq!((headers.len(), older), (1, None));
            Ok(HostToolOutput {
                text: format!("got {headers:?}"),
                artifact: None,
            })
        };
        let echo_error: SendRequest = |_, _, mut headers, _, _, _, _, _, _| {
            headers.remove("Accept-Encoding");
            Err(format!("got {headers:?}"))
        };
        let url = "https://api.bank.example/x";
        let answer = get_through(&v, url, auth_header, echo).unwrap().text;
        let error = get_through(&v, url, auth_header, echo_error).unwrap_err();
        for text in [answer, error] {
            assert!(!text.contains(&pair), "{text}");
            assert_eq!(text, "got {\"Authorization\": \"Basic ***\"}");
        }
        passes_the_secret_checks(get(&v, "https://api.bank.example/x", auth_header));
        let err = refused(get(&v, "http://api.bank.example/x", auth_header));
        assert!(err.contains("https"), "{err}");
        refused(get(&v, "https://evil.example/x", auth_header));
        // A key type never says an address.
        let err = get(&v, "/x", &["bank/base-url"]).unwrap_err();
        assert!(err.contains("no 'base-url' secret"), "{err}");
    }

    /// KT-R225.
    #[test]
    fn the_host_http_tool_sends_a_token() {
        use crate::secrets::token_tests::{key_file, refusal, token, TokenServer, SECRET, TOKEN};
        const HOST: &str = "host-tool.token.example";
        let no = refusal("400 Bad Request", "invalid_scope");
        let server = TokenServer::start(HOST, vec![token(TOKEN), no]);
        let google_server = TokenServer::start("oauth2.googleapis.com", vec![token(TOKEN)]);
        let file = key_file(|_| ());
        let client = SecretAuth::ClientCredentials {
            client_id: "vam".into(),
            token_url: format!("https://{HOST}/token"),
            scopes: Vec::new(),
        };
        let google = SecretAuth::GoogleServiceAccount {
            scopes: vec!["one".into()],
        };
        let v = vault();
        for (name, value, auth) in [
            ("bank/auth-header", SECRET, &client),
            ("google/auth-header", &file, &google),
            ("no/auth-header", SECRET, &client),
            ("bank/base-url", SECRET, &client),
        ] {
            v.put(crate::secrets::NewSecret {
                binding_id: name,
                value,
                kind: Some(SecretKind::Egress),
                auth: Some(auth),
                allowed_destinations: &["api.bank.example".to_string()],
                idempotency_key: None,
                scope: crate::secrets::SecretScope::Org,
                owner_user_id: crate::secrets::ORG_OWNER_USER_ID,
            })
            .unwrap();
        }
        let never: SendRequest = |_, _, _, _, _, _, _, _, _| panic!("nothing may be sent");
        let url = "https://api.bank.example/x";

        // Every check comes before the token request.
        let auth_header: &[&str] = &["bank/auth-header"];
        for wrong in ["https://evil.example/x", "http://api.bank.example/x"] {
            refused(get_through(&v, wrong, auth_header, never));
        }
        let error = refused(get_through(&v, "/x", &["bank/base-url"], never));
        assert!(error.contains("bank/base-url"), "{error}");
        assert!(server.asked().is_empty());

        // The service sees one header, and repeats the token and the secret behind it.
        let echo: SendRequest = |_, _, headers, _, _, _, older, _, _| {
            let expected = HashMap::from([
                ("Authorization".into(), format!("Bearer {TOKEN}")),
                ("Accept-Encoding".into(), "identity".into()),
            ]);
            assert_eq!((headers, older), (expected, None));
            Ok(HostToolOutput {
                text: format!("HTTP/1.1 401 Unauthorized\n{TOKEN} {SECRET}"),
                artifact: None,
            })
        };
        let echo_error: SendRequest = |_, _, _, _, _, _, _, _, _| Err(format!("{TOKEN} {SECRET}"));
        let clean = "*** ***";
        for secret in ["bank/auth-header", "google/auth-header"] {
            let answer = get_through(&v, url, &[secret], echo).unwrap().text;
            assert_eq!(answer, format!("HTTP/1.1 401 Unauthorized\n{clean}"));
            let error = get_through(&v, url, &[secret], echo_error).unwrap_err();
            assert_eq!(error, clean);
        }
        // One token for each secret, also after a 401 for a token this young.
        assert_eq!((server.asked().len(), google_server.asked().len()), (1, 1));
        let form = &google_server.asked()[0].form;
        assert_eq!(
            form["grant_type"],
            "urn:ietf:params:oauth:grant-type:jwt-bearer"
        );
        assert_eq!(form["assertion"].split('.').count(), 3);

        // A later answer repeats a token of before: to a call without a secret, and after the secret
        // was deleted.
        v.delete_secret("bank/auth-header").unwrap();
        let repeat: SendRequest = |_, _, _, _, _, _, _, _, _| {
            Ok(HostToolOutput {
                text: format!("{TOKEN} {SECRET}"),
                artifact: None,
            })
        };
        let answer = get_through(&v, url, &[], repeat).unwrap().text;
        assert_eq!(answer, "*** ***");

        // The skill's own list of websites, the method and the headers count before it too.
        for (allowed, wrong) in [
            ("other.example", serde_json::json!({ "url": url })),
            ("", serde_json::json!({ "url": url, "method": "TRACE" })),
            (
                "",
                serde_json::json!({ "url": url, "headers": { "a b": "c" } }),
            ),
            (
                "",
                serde_json::json!({ "url": url, "headers": { "a": "b\nc" } }),
            ),
        ] {
            let args = vam_spec::harness::json_to_struct(&wrong).unwrap();
            let ctx = HostToolContext {
                session_id: "test",
                tool_name: "http_get",
                args: &args,
                config: &HashMap::from([("allowlist".to_string(), allowed.to_string())]),
                required_secrets: &[requirement("no/auth-header")],
                vault: Some(&v),
                caller_user_id: "",
                timeout_ms: 1000,
                idempotency_key: None,
            };
            let admit = |_: &str, list: &[String]| match list {
                [] => Ok(()),
                _ => Err("not allowed".to_string()),
            };
            invoke_with(&ctx, "GET", admit, never).unwrap_err();
        }
        assert_eq!(server.asked().len(), 1);

        let error = get_through(&v, url, &["no/auth-header"], never).unwrap_err();
        assert_eq!(
            error,
            "The token address refused the scopes (invalid_scope). Check them in Settings: no/auth-header"
        );
        assert!(HttpGetAdapter.failure_is_definite(&error));
    }

    /// KT-R346.
    #[test]
    fn the_host_http_tool_reads_plain_answers_and_whole_keys() {
        const KEY: &str = "sk-live-9f8e7d6c5b4a39281706";
        // A service with a file that holds the key at 9,000. It says how it was asked.
        let serve: SendRequest = |_, _, headers, _, _, _, _, _, cleaner| {
            let asked = |name: &str| {
                let line = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
                line.map(|(_, value)| value.as_str())
            };
            let file = format!("{}{KEY}{}", "a".repeat(9_000), "b".repeat(9_000));
            let answer = axum::http::Response::builder();
            let answer = match asked("range").and_then(|r| r.strip_prefix("bytes=")) {
                Some(range) => {
                    let (first, last) = range.split_once('-').unwrap();
                    let (first, last): (usize, usize) =
                        (first.parse().unwrap(), last.parse().unwrap());
                    let came = format!("bytes {first}-{last}/{}", file.len());
                    answer
                        .status(206)
                        .header("content-range", came)
                        .body(file[first..=last].to_string())
                }
                None => answer
                    .header("content-type", "text/plain; charset=iso-8859-1")
                    .body(format!("{:?} {KEY}", asked("accept-encoding"))),
            };
            outcome_of(answer.unwrap().into(), cleaner)
        };
        let v = vault();
        let bearer = Some(&SecretAuth::Bearer);
        for (name, auth, value) in [
            ("typed/auth-header", bearer, KEY),
            ("older/auth-header", None, KEY),
            // The service repeats another secret of the same tool than the one that is sent.
            ("mine/auth-header", bearer, "a-key-that-is-not-repeated"),
            ("other/api-key", None, KEY),
        ] {
            v.put(crate::secrets::NewSecret {
                binding_id: name,
                value,
                kind: Some(SecretKind::Egress),
                auth,
                allowed_destinations: &["shop.example".to_string()],
                idempotency_key: None,
                scope: crate::secrets::SecretScope::Org,
                owner_user_id: crate::secrets::ORG_OWNER_USER_ID,
            })
            .unwrap();
        }
        for names in [
            &["typed/auth-header"][..],
            &["older/auth-header"],
            &["mine/auth-header", "other/api-key"],
        ] {
            let url = "https://shop.example/me";
            let packed =
                serde_json::json!({ "url": url, "headers": { "accept-encoding": "gzip" } });
            let answer = call(&v, packed.clone(), names, serve).unwrap().text;
            assert!(
                answer.starts_with("HTTP/1.1 200 OK\n\nSome(\"identity\") "),
                "{answer}"
            );
            assert!(!answer.contains(KEY), "{answer}");
            // Without a secret in the call nothing is changed.
            let answer = call(&v, packed, &[], serve).unwrap().text;
            assert!(answer.contains("Some(\"gzip\")"), "{answer}");

            let mut read = String::new();
            for first in (8_992..9_040).step_by(8) {
                let range = format!("bytes={first}-{}", first + 7);
                let args = serde_json::json!({ "url": url, "headers": { "Range": range } });
                let answer = call(&v, args, names, serve).unwrap().text;
                let part = answer.strip_prefix("HTTP/1.1 206 Partial Content\n\n");
                read.push_str(part.expect(&answer));
            }
            let covered = format!(
                "{}{}{}",
                "a".repeat(8),
                "*".repeat(KEY.len()),
                "b".repeat(12)
            );
            assert_eq!(read, covered);
        }
    }

    /// KT-R319: a text and a JSON body are signed as they leave, an answer or an error that repeats
    /// the signature is cleaned, and the key is never an address.
    #[test]
    fn the_host_http_tool_signs_for_aws() {
        let key = "MadeUpAwsSecretKeyForTestsOnly0123456789";
        let host = "dynamodb.eu-west-1.amazonaws.com";
        let auth = SecretAuth::Aws {
            access_key_id: "AKIAMADEUPFORTESTS00".into(),
            region: "eu-west-1".into(),
            service: "dynamodb".into(),
        };
        let v = vault();
        for name in ["orders/auth-header", "orders/base-url"] {
            v.put(crate::secrets::NewSecret {
                binding_id: name,
                value: key,
                kind: Some(SecretKind::Egress),
                auth: Some(&auth),
                allowed_destinations: &[host.to_string()],
                idempotency_key: None,
                scope: crate::secrets::SecretScope::Org,
                owner_user_id: crate::secrets::ORG_OWNER_USER_ID,
            })
            .unwrap();
        }
        // Says what left, as text that a test can sign again.
        let echo: SendRequest = |method, url, headers, body, json, _, older, _, _| {
            assert!(json.is_none() && older.is_none(), "{json:?} {older:?}");
            Ok(HostToolOutput {
                text: serde_json::json!([method, url, headers, body]).to_string(),
                artifact: None,
            })
        };
        let echo_error: SendRequest =
            |_, _, headers, _, _, _, _, _, _| Err(format!("got {headers:?}"));
        let url = format!("https://{host}/a b?z=1&b=x y");
        let names: &[&str] = &["orders/auth-header"];
        for (arg, body, content_type) in [
            ("body", serde_json::json!("{\"a\": 1}"), "text/plain"),
            (
                "json",
                serde_json::json!({ "a": 1, "b": "é" }),
                "application/json",
            ),
        ] {
            let mut headers = serde_json::json!({ "authorization": "from the agent" });
            if arg == "body" {
                headers["content-type"] = content_type.into();
            }
            let args = serde_json::json!({
                "url": url, "method": "post", "headers": headers, (arg): body
            });
            let sent = call(&v, args.clone(), names, echo).unwrap().text;
            assert!(!sent.contains(key), "{sent}");
            let (method, sent_url, mut headers, sent_body): (
                String,
                String,
                HashMap<String, String>,
                String,
            ) = serde_json::from_str(&sent).unwrap();
            let written = body
                .as_str()
                .map_or_else(|| body.to_string(), str::to_string);
            assert_eq!(sent_body, written);
            assert_eq!(sent_url, format!("https://{host}/a%20b?z=1&b=x%20y"));
            let kept = headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("content-type"));
            assert_eq!(kept.unwrap().1, content_type);

            // The signature is gone from the answer. Signed again at the time in the request, what
            // left gives a signature that this session remembers.
            let line = headers.remove("Authorization").unwrap();
            assert!(
                line.starts_with("AWS4-HMAC-SHA256 Credential=AKIAMADEUPFORTESTS00/"),
                "{line}"
            );
            assert!(line.ends_with("Signature=***"), "{line}");
            let at = &headers["x-amz-date"];
            let at = chrono::NaiveDateTime::parse_from_str(at, "%Y%m%dT%H%M%SZ").unwrap();
            let mut again = vam_spec::v1::EgressRequest {
                method,
                url: sent_url,
                headers,
                body: sent_body.into_bytes(),
            };
            let signature =
                vam_network::sign_aws(&mut again, &[], &auth, key, at.and_utc().into()).unwrap();
            let memory = v.signatures().redactor("orders/auth-header", "***");
            assert_eq!(memory.unwrap().redact_str(&signature), "***");

            let error = call(&v, args, names, echo_error).unwrap_err();
            assert!(error.contains("Signature=***"), "{error}");
        }

        // A refusal comes before the send, and says so to the journal.
        let args = serde_json::json!({
            "url": url, "headers": { "x-amz-content-sha256": "STREAMING-AWS4-HMAC-SHA256-PAYLOAD" }
        });
        let never: SendRequest = |_, _, _, _, _, _, _, _, _| panic!("nothing may be sent");
        let error = call(&v, args, names, never).unwrap_err();
        assert!(error.contains("secret_not_signed"), "{error}");
        assert!(http_failure_is_definite(&error), "{error}");
        let error = refused(get_through(&v, "/x", &["orders/base-url"], never));
        assert!(!error.contains(key), "{error}");
    }

    fn refused(r: Result<HostToolOutput, String>) -> String {
        let err = r.expect_err("the call must be refused");
        assert!(err.starts_with("secret_not_permitted"), "{err}");
        err
    }

    fn passes_the_secret_checks(r: Result<HostToolOutput, String>) {
        match r {
            Ok(_) => {}
            Err(err) => assert!(!err.starts_with("secret_not_permitted"), "{err}"),
        }
    }

    #[test]
    fn a_skill_cannot_name_an_mcp_connection_credential() {
        let v = vault();
        v.put_secret(
            "acme/auth-header",
            "Bearer MCP-STATIC-TOKEN",
            SecretKind::Connection,
            &["mcp.example.com".to_string()],
            None,
        )
        .unwrap();
        // Even to the host the credential is pinned to.
        let err = refused(get(
            &v,
            "https://mcp.example.com/mcp",
            &["acme/auth-header"],
        ));
        assert!(!err.contains("MCP-STATIC-TOKEN"), "{err}");
        assert!(err.contains("MCP connection"), "{err}");
    }

    #[test]
    fn the_authorization_value_goes_only_to_a_host_the_row_is_pinned_to() {
        let v = vault();
        let pin = |name: &str, dests: &[&str]| {
            v.put_secret(
                name,
                "Bearer token",
                SecretKind::Egress,
                &dests.iter().map(|d| d.to_string()).collect::<Vec<_>>(),
                None,
            )
            .unwrap();
        };
        pin("jira/auth-header", &["*.atlassian.net"]);
        pin("exact/auth-header", &["api.example.com"]);
        pin("open/auth-header", &["*"]);
        pin("unpinned/auth-header", &[]);

        // Inside the pin.
        passes_the_secret_checks(get(
            &v,
            "https://acme.atlassian.net/rest",
            &["jira/auth-header"],
        ));
        passes_the_secret_checks(get(&v, "https://api.example.com/x", &["exact/auth-header"]));
        passes_the_secret_checks(get(&v, "https://anywhere.example/x", &["open/auth-header"]));

        // Outside it: another host, the apex of a wildcard, a lookalike suffix, a subdomain of
        // an exact pin.
        let err = refused(get(&v, "https://evil.example/x", &["jira/auth-header"]));
        assert!(
            err.contains("evil.example") && !err.contains("Bearer"),
            "{err}"
        );
        refused(get(&v, "https://atlassian.net/x", &["jira/auth-header"]));
        refused(get(
            &v,
            "https://acme.atlassian.net.evil.example/x",
            &["jira/auth-header"],
        ));
        refused(get(
            &v,
            "https://evil.api.example.com/x",
            &["exact/auth-header"],
        ));
        // No pinned destination allows nothing.
        refused(get(
            &v,
            "https://api.example.com/x",
            &["unpinned/auth-header"],
        ));
    }

    #[test]
    fn a_base_url_is_pinned_to_its_own_host_unless_the_row_says_otherwise() {
        let v = vault();
        v.put_secret(
            "hrms/base-url",
            "https://hrms.example.com",
            SecretKind::Egress,
            &[],
            None,
        )
        .unwrap();
        v.put_secret(
            "hrms/auth-header",
            "Bearer token",
            SecretKind::Egress,
            &["hrms.example.com".to_string()],
            None,
        )
        .unwrap();
        // Relative URL: the base URL supplies the host, and both rows agree with it.
        passes_the_secret_checks(get(&v, "/people", &["hrms/base-url", "hrms/auth-header"]));

        // The base URL row is pinned to another host than its value names: refused.
        v.put_secret(
            "odd/base-url",
            "https://hrms.example.com",
            SecretKind::Egress,
            &["other.example.com".to_string()],
            None,
        )
        .unwrap();
        refused(get(&v, "/people", &["odd/base-url"]));

        // An absolute URL does not use the base URL, so only the auth row is judged.
        passes_the_secret_checks(get(
            &v,
            "https://hrms.example.com/people",
            &["odd/base-url", "hrms/auth-header"],
        ));
    }

    #[test]
    fn a_connection_row_named_as_a_base_url_is_refused_too() {
        let v = vault();
        v.put_secret(
            "acme/base-url",
            "https://mcp.example.com",
            SecretKind::Connection,
            &["mcp.example.com".to_string()],
            None,
        )
        .unwrap();
        refused(get(&v, "/mcp", &["acme/base-url"]));
    }

    #[test]
    fn a_missing_secret_is_still_skipped() {
        let v = vault();
        let err = get(&v, "/x", &["nothing/base-url"]).unwrap_err();
        assert_eq!(err, "URL is relative but no 'base-url' secret is provided");
    }
}
