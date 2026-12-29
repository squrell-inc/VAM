use std::sync::Arc;

use axum::body::Body;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use vam_security::{CedarPolicyEngine, PolicyDecisionPoint, PolicyMode};

use crate::error::OrchestratorError;
use crate::keys::{AuthenticatedKey, BROKERS_ADMIN_SCOPE, USERS_ADMIN_SCOPE};
use crate::workflow::SqliteWorkflowStore;

pub const CONTROL_PLANE_POLICY: &str = r#"
// Scope matching is enforced in Rust before Cedar evaluation; this policy allows
// authenticated API-key principals that reach the PDP.
permit (
  principal,
  action,
  resource
);
"#;

#[derive(Clone)]
pub struct AuthContext {
    pub key: AuthenticatedKey,
}

impl AuthContext {
    /// Control-plane owner for rows created by this caller.
    /// Session tokens stamp the logged-in `users.user_id`. API keys stamp
    /// the bound `api_keys.owner_user_id` (bootstrap stays `operator`).
    pub fn owner_user_id(&self) -> &str {
        crate::owner::owner_user_id_for_authenticated_key(&self.key.record)
    }

    /// Persisted role of the bound user. Isolation filters attach to this.
    pub fn role(&self) -> crate::users::UserRole {
        self.key.role
    }

    /// True when the caller holds `users:admin` (org admin / operator).
    pub fn has_users_admin(&self) -> bool {
        self.key
            .record
            .scopes
            .iter()
            .any(|s| s == crate::keys::USERS_ADMIN_SCOPE)
    }

    /// The id of the App this key is bound to: `Some` only for an App key (`target_kind` is
    /// exactly `app`). Session tokens and ordinary keys have no target and give `None`.
    pub fn app_key(&self) -> Option<&str> {
        match self.key.record.target_kind.as_deref() {
            Some(crate::keys::TARGET_KIND_APP) => self.key.record.target_id.as_deref(),
            _ => None,
        }
    }

    /// True when the caller holds `keys:admin` (bootstrap / operator).
    pub fn has_keys_admin(&self) -> bool {
        self.key
            .record
            .scopes
            .iter()
            .any(|s| s == crate::keys::KEYS_ADMIN_SCOPE)
    }
}

#[derive(Clone)]
pub struct ControlPlanePdp {
    _inner: Arc<dyn PolicyDecisionPoint>,
}

impl ControlPlanePdp {
    pub fn new() -> Result<Self, OrchestratorError> {
        let engine = CedarPolicyEngine::empty(PolicyMode::Enforce, 1).map_err(|e| {
            OrchestratorError::Core(format!("control-plane Cedar compile failed: {}", e))
        })?;
        Ok(Self {
            _inner: Arc::new(engine),
        })
    }

    /// Scope checks are authoritative in v1; principals are formatted as
    /// `ApiKey::"<id>"` for audit compatibility with Cedar tooling.
    pub fn authorize(
        &self,
        auth: &AuthContext,
        _action: &str,
        required_scope: &str,
    ) -> Result<(), OrchestratorError> {
        if auth.key.record.scopes.iter().any(|s| s == "keys:admin") {
            return Ok(());
        }
        if auth.key.record.scopes.iter().any(|s| s == required_scope) {
            Ok(())
        } else {
            Err(OrchestratorError::PermissionDenied(format!(
                "missing required scope '{}'",
                required_scope
            )))
        }
    }

    /// Changing the node's models, their prices and the money limit per run is open to an
    /// organization admin as well as the operator (MS-R50). Any other node setting stays with
    /// `brokers:admin`.
    pub fn authorize_model_change(
        &self,
        auth: &AuthContext,
        action: &str,
    ) -> Result<(), OrchestratorError> {
        self.authorize(auth, action, BROKERS_ADMIN_SCOPE)
            .or_else(|_| self.authorize(auth, action, USERS_ADMIN_SCOPE))
    }
}

impl<S> FromRequestParts<S> for AuthContext
where
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<AuthContext>()
            .cloned()
            .ok_or_else(|| {
                (
                    StatusCode::UNAUTHORIZED,
                    axum::Json(serde_json::json!({
                        "code": "UNAUTHENTICATED",
                        "message": "missing bearer token",
                        "retryable": false
                    })),
                )
                    .into_response()
            })
    }
}

/// What an App key hears on every route it may not reach.
pub const APP_KEY_REFUSAL: &str = "an App key reaches only its own App";

/// Longest raw path an App key may send, in bytes.
const APP_KEY_PATH_MAX: usize = 256;

/// One segment of an allowlisted path: a literal, the key's own App id, or a Space id (the
/// handler checks that the Space belongs to the App).
enum Seg {
    Lit(&'static str),
    OwnApp,
    SpaceId,
    /// One run id as a client sends it: the URN with `:` and `/` percent-encoded.
    RunId,
}

struct Row {
    method: Method,
    segs: &'static [Seg],
}

/// Default deny: the only routes an App key may call. One row per route; `OwnApp` matches the
/// key's own App id. Later phases add rows here and nowhere else.
fn app_key_allowlist() -> [Row; 13] {
    [
        Row {
            method: Method::GET,
            segs: &[
                Seg::Lit("v1"),
                Seg::Lit("apps"),
                Seg::OwnApp,
                Seg::Lit("surface"),
            ],
        },
        Row {
            method: Method::GET,
            segs: &[Seg::Lit("v1"), Seg::Lit("apps"), Seg::OwnApp],
        },
        Row {
            method: Method::GET,
            segs: &[
                Seg::Lit("v1"),
                Seg::Lit("apps"),
                Seg::OwnApp,
                Seg::Lit("spaces"),
            ],
        },
        Row {
            method: Method::POST,
            segs: &[
                Seg::Lit("v1"),
                Seg::Lit("apps"),
                Seg::OwnApp,
                Seg::Lit("spaces"),
            ],
        },
        Row {
            method: Method::GET,
            segs: &[
                Seg::Lit("v1"),
                Seg::Lit("apps"),
                Seg::OwnApp,
                Seg::Lit("spaces"),
                Seg::SpaceId,
            ],
        },
        // Keeps or erases one of the App's own Spaces; the handler needs `spaces:create`.
        Row {
            method: Method::PUT,
            segs: &[
                Seg::Lit("v1"),
                Seg::Lit("apps"),
                Seg::OwnApp,
                Seg::Lit("spaces"),
                Seg::SpaceId,
            ],
        },
        Row {
            method: Method::DELETE,
            segs: &[
                Seg::Lit("v1"),
                Seg::Lit("apps"),
                Seg::OwnApp,
                Seg::Lit("spaces"),
                Seg::SpaceId,
            ],
        },
        // Reads per-Space usage of its own App.
        Row {
            method: Method::GET,
            segs: &[
                Seg::Lit("v1"),
                Seg::Lit("apps"),
                Seg::OwnApp,
                Seg::Lit("usage"),
            ],
        },
        // Starts a run in one of the App's own Spaces; `start_run` narrows it (`app_runs`).
        Row {
            method: Method::POST,
            segs: &[Seg::Lit("v1"), Seg::Lit("runs")],
        },
        // Reads its own App's runs: the list is forced to the App, a status or events read of a
        // run stamped with another App (or none) is a 404.
        Row {
            method: Method::GET,
            segs: &[Seg::Lit("v1"), Seg::Lit("runs")],
        },
        Row {
            method: Method::GET,
            segs: &[Seg::Lit("v1"), Seg::Lit("runs"), Seg::RunId],
        },
        Row {
            method: Method::GET,
            segs: &[
                Seg::Lit("v1"),
                Seg::Lit("runs"),
                Seg::RunId,
                Seg::Lit("events"),
            ],
        },
        // The run's status lines (TB-R33): the same read as the run itself, so the handler
        // narrows it to the key's own App's runs.
        Row {
            method: Method::GET,
            segs: &[
                Seg::Lit("v1"),
                Seg::Lit("runs"),
                Seg::RunId,
                Seg::Lit("status"),
            ],
        },
    ]
}

/// Every byte is printable ASCII and none is `\`, `;`, `?` or `#`. A `%` is allowed only as the
/// two escapes a run id needs (`%3A` for `:` and `%2F` for `/`), so no other escape can decode
/// into a different path; only a run id segment accepts them ([`is_run_segment`]).
fn raw_path_bytes_ok(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%' {
            match bytes.get(i + 1..i + 3) {
                Some(b"3A" | b"3a" | b"2F" | b"2f") => {
                    i += 3;
                    continue;
                }
                _ => return false,
            }
        }
        if !(0x21..=0x7e).contains(&b) || matches!(b, b'\\' | b';' | b'?' | b'#') {
            return false;
        }
        i += 1;
    }
    true
}

/// A run id segment: letters, digits, `.`, `_`, `-`, and the encoded `:` and `/` of a URN.
fn is_run_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 200
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'%'))
}

/// True when an App key bound to `own_app` may send `method` to the raw request path.
///
/// Works on the raw path and refuses anything that could decode, normalise or trim into another
/// id before it asks for byte equality, because axum decodes `%xx` for handlers and the
/// handlers trim ids: the matcher must never accept a path the handler would read differently.
/// Everything must hold: `own_app` has the App id shape; the path starts with `/`, is at most
/// 256 bytes, and every byte is printable ASCII (`0x21..=0x7e`) other than `% \ ; ? #`; no
/// segment is empty, `.` or `..`; and some row has the exact method (HEAD and OPTIONS fail), the
/// same segment count, byte-equal literals (case sensitive) and `own_app` in the `OwnApp` slot.
pub(crate) fn app_key_allows(method: &Method, raw_path: &str, own_app: &str) -> bool {
    if !crate::spaces::has_id_shape(own_app, crate::apps::APP_PREFIX) {
        return false;
    }
    let bytes = raw_path.as_bytes();
    if bytes.first() != Some(&b'/') || bytes.len() > APP_KEY_PATH_MAX {
        return false;
    }
    if !raw_path_bytes_ok(bytes) {
        return false;
    }
    let segments: Vec<&str> = raw_path[1..].split('/').collect();
    if segments
        .iter()
        .any(|s| s.is_empty() || *s == "." || *s == "..")
    {
        return false;
    }
    app_key_allowlist().iter().any(|row| {
        row.method == *method
            && row.segs.len() == segments.len()
            && row.segs.iter().zip(&segments).all(|(seg, got)| match seg {
                Seg::Lit(lit) => lit == got,
                Seg::OwnApp => *got == own_app,
                Seg::SpaceId => crate::spaces::is_space_id(got),
                Seg::RunId => is_run_segment(got),
            })
    })
}

/// Inner layer, wired just before `key_layer`, so the order is bearer, key limits, narrowing,
/// router. An App key is refused here unless the allowlist has its method and path, before the
/// router's handler runs; the refusal is charged to the key's bucket and marked authenticated,
/// so it never costs the caller's IP. A request with no `AuthContext` (the public routes) and
/// every other key pass through. It runs after route matching, so unknown paths are refused too.
pub async fn app_key_narrowing_layer(req: Request<Body>, next: Next) -> Response {
    let refuse = match req
        .extensions()
        .get::<AuthContext>()
        .and_then(|a| a.app_key())
    {
        Some(own) => !app_key_allows(req.method(), req.uri().path(), own),
        None => false,
    };
    if refuse {
        // The stream is for signed-in people: its refusal names the reason (TB-R39) and keeps
        // the standard text after it.
        let msg = if req.uri().path() == "/v1/stream" {
            format!("app_keys_not_supported: {APP_KEY_REFUSAL}")
        } else {
            APP_KEY_REFUSAL.to_string()
        };
        let err: crate::api::error::ApiError = OrchestratorError::PermissionDenied(msg).into();
        return err.into_response();
    }
    next.run(req).await
}

pub async fn bearer_auth_middleware(
    store: Arc<SqliteWorkflowStore>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    let path = req.uri().path();
    if path == "/v1/health"
        || path == "/openapi.yaml"
        || path == "/docs"
        || path.starts_with("/docs/")
        || path == "/v1/login"
        || path == "/v1/login/refresh"
    {
        return next.run(req).await;
    }

    let token = extract_bearer(req.headers());
    let token = match token {
        Some(t) => t,
        None => {
            return (
                StatusCode::UNAUTHORIZED,
                axum::Json(serde_json::json!({
                    "code": "UNAUTHENTICATED",
                    "message": "Authorization: Bearer vam_sk_... required",
                    "retryable": false
                })),
            )
                .into_response();
        }
    };

    match store.authenticate_bearer(&token) {
        Ok(auth) => {
            req.extensions_mut().insert(AuthContext { key: auth });
            next.run(req).await
        }
        Err(e) => {
            // Identity read must not leak a 403 body for a dead credential.
            // The VAM app treats 401 as "session gone"; 403 on `/v1/users` already
            // means "I am a member without users:admin".
            let err = if path == "/v1/me" {
                match e {
                    OrchestratorError::PermissionDenied(_) => OrchestratorError::Unauthenticated,
                    other => other,
                }
            } else {
                e
            };
            let api_err: crate::api::error::ApiError = err.into();
            api_err.into_response()
        }
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)] // test module position left as is; moving it is a src/ layout change
mod tests {
    use super::*;
    use crate::keys::{
        ApiKeyRecord, AuthSource, AuthenticatedKey, PUBLISH_GRANT_SCOPE, USERS_ADMIN_SCOPE,
    };
    use crate::users::UserRole;

    #[test]
    fn replay_key_is_1_to_255_printable_ascii_bytes() {
        use axum::http::HeaderValue;
        let with = |value: &[u8]| {
            let mut headers = HeaderMap::new();
            headers.insert(
                "Idempotency-Key",
                HeaderValue::from_bytes(value).expect("header value"),
            );
            require_replay_key(&headers)
        };
        assert_eq!(with(b"abc-123_~!").unwrap(), "abc-123_~!");
        assert_eq!(with(b"  padded  ").unwrap(), "padded", "trimmed");
        assert_eq!(with(&[b'k'; 255]).unwrap().len(), 255);
        for bad in [
            &[b'k'; 256][..],
            b"has space",
            b"tab\there",
            "caf\u{e9}".as_bytes(),
        ] {
            assert!(
                matches!(with(bad), Err(OrchestratorError::InvalidContract(_))),
                "{bad:?}"
            );
        }
        for blank in [&b""[..], b"   "] {
            assert!(matches!(
                with(blank),
                Err(OrchestratorError::MissingIdempotencyKey)
            ));
        }
        assert!(matches!(
            require_replay_key(&HeaderMap::new()),
            Err(OrchestratorError::MissingIdempotencyKey)
        ));
    }

    fn auth_with_scopes(scopes: &[&str]) -> AuthContext {
        AuthContext {
            key: AuthenticatedKey {
                record: ApiKeyRecord {
                    key_id: "test-key".to_string(),
                    name: "test".to_string(),
                    sha256_secret: "hash".to_string(),
                    principal: "User::\"tester\"".to_string(),
                    scopes: scopes.iter().map(|s| (*s).to_string()).collect(),
                    created_at: 1,
                    last_used_at: None,
                    revoked_at: None,
                    owner_user_id: crate::users::LOCAL_USER_ID.to_string(),
                    ..Default::default()
                },
                source: AuthSource::ApiKey,
                role: UserRole::Member,
            },
        }
    }

    #[test]
    fn users_admin_scope_denied_without_grant() {
        let pdp = ControlPlanePdp::new().expect("pdp");
        let err = pdp
            .authorize(
                &auth_with_scopes(&["catalog:write", "sessions:write"]),
                "AdminUsers",
                USERS_ADMIN_SCOPE,
            )
            .expect_err("missing users:admin");
        assert!(
            matches!(err, OrchestratorError::PermissionDenied(ref msg) if msg.contains(USERS_ADMIN_SCOPE)),
            "{err}"
        );
    }

    #[test]
    fn catalog_write_does_not_imply_publish_grant() {
        let pdp = ControlPlanePdp::new().expect("pdp");
        let writer = auth_with_scopes(&["catalog:write"]);
        let err = pdp
            .authorize(&writer, "GrantPublish", PUBLISH_GRANT_SCOPE)
            .expect_err("catalog:write must not satisfy publish:grant");
        assert!(
            matches!(err, OrchestratorError::PermissionDenied(ref msg) if msg.contains(PUBLISH_GRANT_SCOPE)),
            "{err}"
        );
        pdp.authorize(
            &auth_with_scopes(&[PUBLISH_GRANT_SCOPE]),
            "GrantPublish",
            PUBLISH_GRANT_SCOPE,
        )
        .expect("explicit publish:grant is enough");
        pdp.authorize(
            &auth_with_scopes(&[USERS_ADMIN_SCOPE]),
            "AdminUsers",
            USERS_ADMIN_SCOPE,
        )
        .expect("explicit users:admin is enough");
    }

    #[test]
    fn keys_admin_still_satisfies_new_scopes() {
        let pdp = ControlPlanePdp::new().expect("pdp");
        let operator = auth_with_scopes(&["keys:admin"]);
        pdp.authorize(&operator, "AdminUsers", USERS_ADMIN_SCOPE)
            .expect("keys:admin bypass");
        pdp.authorize(&operator, "GrantPublish", PUBLISH_GRANT_SCOPE)
            .expect("keys:admin bypass");
    }

    // ----- App key narrowing -----

    const APP: &str = "app_abcdefghijklmnopqrstuvwxyz";

    fn good_path() -> String {
        format!("/v1/apps/{APP}")
    }

    #[test]
    fn an_app_key_cannot_reach_memories() {
        let one = "/v1/me/memories/f_01HZZZZZZZZZZZZZZZZZZZZZZA";
        for (method, path) in [
            (Method::GET, "/v1/me/memories"),
            (Method::PATCH, one),
            (Method::DELETE, one),
            (Method::DELETE, "/v1/me/memories"),
        ] {
            assert!(!app_key_allows(&method, path, APP), "{method} {path}");
        }
    }

    #[test]
    fn app_key_allows_only_get_of_its_own_app() {
        assert!(app_key_allows(&Method::GET, &good_path(), APP));
        for method in [
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::PATCH,
            Method::HEAD,
            Method::OPTIONS,
            Method::TRACE,
            Method::CONNECT,
        ] {
            assert!(!app_key_allows(&method, &good_path(), APP), "{method}");
        }
        let other = "app_zyxwvutsrqponmlkjihgfedcba";
        let long = format!("/v1/apps/{APP}/{}", "a".repeat(300));
        let bad: Vec<String> = vec![
            "/v1/apps".into(),
            "/v1/apps/".into(),
            "/v1".into(),
            "/".into(),
            "".into(),
            format!("/v1/apps/{APP}/"),
            format!("/v1/apps/{APP}/keys"),
            format!("/v1/apps/{APP}/owner"),
            format!("/v1/apps/{APP}/deactivate"),
            format!("//v1/apps/{APP}"),
            format!("/v1//apps/{APP}"),
            format!("/v1/apps//{APP}"),
            format!("/v1/apps/./{APP}"),
            format!("/v1/apps/{APP}/.."),
            format!("/v1/apps/{APP}/."),
            format!("/v1/apps/%61{}", &APP[1..]),
            format!("/v1/apps/{APP}%2f"),
            format!("/v1/apps/%2e%2e/{APP}"),
            format!("/v1/apps/{APP};x"),
            format!("/v1/apps/{APP}\\x"),
            format!("/v1/apps/{APP}\t"),
            format!("/v1/apps/{APP} "),
            format!("/v1/apps/ {APP}"),
            format!("/v1/apps/{APP}\u{e9}"),
            format!("/v1/apps/{}", APP.to_uppercase()),
            format!("/v1/apps/{APP}x"),
            format!("/v1/apps/x{APP}"),
            format!("/v1/apps/{other}"),
            format!("/V1/apps/{APP}"),
            format!("/v1/Apps/{APP}"),
            format!("v1/apps/{APP}"),
            format!("/v1/apps/{APP}?x=1"),
            format!("/v1/apps/{APP}#f"),
            long,
        ];
        for path in &bad {
            assert!(!app_key_allows(&Method::GET, path, APP), "{path:?}");
        }
        // An own id that is not the App id shape never matches, not even itself.
        for own in [
            "",
            "app_",
            "app_short",
            "APP_abcdefghijklmnopqrstuvwxyz",
            "sp_abcdefghijklmnopqrstuvwxyz",
        ] {
            assert!(
                !app_key_allows(&Method::GET, &format!("/v1/apps/{own}"), own),
                "{own:?}"
            );
        }
    }

    #[test]
    fn no_single_byte_edit_of_the_good_path_is_allowed() {
        let good = good_path();
        let bytes = good.as_bytes();
        let allowed = |candidate: &[u8]| {
            std::str::from_utf8(candidate)
                .map(|p| p != good && app_key_allows(&Method::GET, p, APP))
                .unwrap_or(false)
        };
        let mut tried = 0usize;
        for i in 0..=bytes.len() {
            for b in 0x00u8..=0x7f {
                let mut v = bytes.to_vec();
                v.insert(i, b);
                tried += 1;
                assert!(
                    !allowed(&v),
                    "insert {b:#04x} at {i}: {:?}",
                    String::from_utf8_lossy(&v)
                );
            }
        }
        for i in 0..bytes.len() {
            let mut v = bytes.to_vec();
            v.remove(i);
            tried += 1;
            assert!(
                !allowed(&v),
                "delete at {i}: {:?}",
                String::from_utf8_lossy(&v)
            );
            for b in [b'%', b'\\', b';', b'?', b'#', b' ', b'\t', 0u8] {
                let mut v = bytes.to_vec();
                v[i] = b;
                tried += 1;
                assert!(!allowed(&v), "replace at {i} with {b:#04x}");
            }
        }
        assert!(tried > 4000, "{tried}");
        assert!(
            app_key_allows(&Method::GET, &good, APP),
            "the original still passes"
        );
    }

    #[test]
    fn the_allowlist_is_exactly_the_pinned_table() {
        let render = |row: &Row| {
            let segs: Vec<String> = row
                .segs
                .iter()
                .map(|s| match s {
                    Seg::Lit(l) => (*l).to_string(),
                    Seg::OwnApp => "{own}".to_string(),
                    Seg::SpaceId => "{space}".to_string(),
                    Seg::RunId => "{run}".to_string(),
                })
                .collect();
            format!("{} /{}", row.method, segs.join("/"))
        };
        let table: Vec<String> = app_key_allowlist().iter().map(render).collect();
        // A new row fails here until this list is edited on purpose, in a reviewed change.
        assert_eq!(
            table,
            vec![
                "GET /v1/apps/{own}/surface".to_string(),
                "GET /v1/apps/{own}".to_string(),
                "GET /v1/apps/{own}/spaces".to_string(),
                "POST /v1/apps/{own}/spaces".to_string(),
                "GET /v1/apps/{own}/spaces/{space}".to_string(),
                "PUT /v1/apps/{own}/spaces/{space}".to_string(),
                "DELETE /v1/apps/{own}/spaces/{space}".to_string(),
                "GET /v1/apps/{own}/usage".to_string(),
                "POST /v1/runs".to_string(),
                "GET /v1/runs".to_string(),
                "GET /v1/runs/{run}".to_string(),
                "GET /v1/runs/{run}/events".to_string(),
                "GET /v1/runs/{run}/status".to_string(),
            ]
        );
    }

    #[test]
    fn an_app_key_reads_runs_only_by_an_encoded_run_id() {
        let run = "urn%3Avam%3Arun%3Alocal.vam.dev%2Facme%2Frun-18ec7f5";
        assert!(app_key_allows(&Method::GET, "/v1/runs", APP));
        assert!(app_key_allows(
            &Method::GET,
            &format!("/v1/runs/{run}"),
            APP
        ));
        assert!(app_key_allows(
            &Method::GET,
            &format!("/v1/runs/{run}/events"),
            APP
        ));
        assert!(app_key_allows(
            &Method::GET,
            &format!("/v1/runs/{run}/status"),
            APP
        ));
        assert!(!app_key_allows(
            &Method::POST,
            &format!("/v1/runs/{run}/status"),
            APP
        ));
        assert!(app_key_allows(&Method::POST, "/v1/runs", APP));
        for (method, path) in [
            (Method::POST, format!("/v1/runs/{run}")),
            (Method::POST, format!("/v1/runs/{run}/stop")),
            (Method::POST, format!("/v1/runs/{run}/cancel")),
            (Method::POST, format!("/v1/runs/{run}/messages")),
            (Method::GET, format!("/v1/runs/{run}/receipt")),
            (Method::GET, format!("/v1/runs/{run}/evidence")),
            (Method::GET, format!("/v1/runs/{run}/trajectory")),
            (Method::DELETE, "/v1/runs".to_string()),
            // A literal slash makes more segments; any other escape is refused outright.
            (
                Method::GET,
                "/v1/runs/urn:vam:run:local.vam.dev/acme/run-1".to_string(),
            ),
            (Method::GET, "/v1/runs/run%41".to_string()),
            (Method::GET, "/v1/runs/%2e%2e".to_string()),
            (Method::GET, "/v1/runs/a%252Fb".to_string()),
            (Method::GET, "/v1/runs/%".to_string()),
            (Method::GET, "/v1/runs/%3".to_string()),
            (Method::GET, "/v1/runs/..".to_string()),
            (Method::GET, "/v1/runs/a;b".to_string()),
            (Method::GET, format!("/v1/runs/{}", "a".repeat(201))),
        ] {
            assert!(!app_key_allows(&method, &path, APP), "{method} {path}");
        }
    }

    fn app_context(app_id: &str) -> AuthContext {
        let mut ctx = auth_with_scopes(&["runs:start"]);
        ctx.key.record.target_kind = Some("app".to_string());
        ctx.key.record.target_id = Some(app_id.to_string());
        ctx
    }

    fn stub(ctx: Option<AuthContext>) -> axum::Router {
        use axum::routing::{get, post};
        let router = axum::Router::new()
            .route("/v1/apps/{id}", get(|| async { "app" }))
            .route(
                "/v1/me",
                get(|| async { "me" }).post(|| async { "me-post" }),
            )
            .route("/v1/health", post(|| async { "health" }))
            .layer(axum::middleware::from_fn(app_key_narrowing_layer));
        match ctx {
            None => router,
            Some(ctx) => router.layer(axum::middleware::from_fn(
                move |mut req: Request<Body>, next: Next| {
                    let ctx = ctx.clone();
                    async move {
                        req.extensions_mut().insert(ctx);
                        next.run(req).await
                    }
                },
            )),
        }
    }

    async fn status_of(router: &axum::Router, method: &str, uri: &str) -> (StatusCode, String) {
        use tower::ServiceExt;
        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    #[tokio::test]
    async fn the_layer_passes_no_context_and_an_ordinary_key_and_refuses_an_app_key() {
        // No AuthContext (a public route): passes.
        let open = stub(None);
        assert_eq!(status_of(&open, "GET", "/v1/me").await.0, StatusCode::OK);
        // An ordinary key: passes everywhere, including routes an App key never reaches.
        let ordinary = stub(Some(auth_with_scopes(&["runs:write"])));
        assert_eq!(
            status_of(&ordinary, "GET", "/v1/me").await.0,
            StatusCode::OK
        );
        assert_eq!(
            status_of(&ordinary, "GET", &good_path()).await.0,
            StatusCode::OK
        );
        // An App key: its own App only, 403 with the one text everywhere else, the method
        // router's 405 and the router's 404 included.
        let app = stub(Some(app_context(APP)));
        assert_eq!(
            status_of(&app, "GET", &good_path()).await,
            (StatusCode::OK, "app".into())
        );
        for (method, uri) in [
            ("GET", "/v1/me"),
            ("POST", "/v1/me"),
            ("POST", good_path().as_str()),
            ("GET", "/v1/apps/app_zyxwvutsrqponmlkjihgfedcba"),
            ("GET", "/v1/nope"),
            ("POST", "/v1/health"),
        ] {
            let (status, body) = status_of(&app, method, uri).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert!(body.contains(APP_KEY_REFUSAL), "{body}");
        }
    }

    #[tokio::test]
    async fn an_app_key_cannot_set_a_display_name() {
        use axum::routing::put;
        let router = axum::Router::new()
            .route("/v1/me/display-name", put(|| async { "named" }))
            .route("/v1/users/{id}/display-name", put(|| async { "named" }))
            .layer(axum::middleware::from_fn(app_key_narrowing_layer));
        let app_router = {
            let ctx = app_context(APP);
            router.layer(axum::middleware::from_fn(
                move |mut req: Request<Body>, next: Next| {
                    let ctx = ctx.clone();
                    async move {
                        req.extensions_mut().insert(ctx);
                        next.run(req).await
                    }
                },
            ))
        };
        for uri in ["/v1/me/display-name", "/v1/users/usr_abc/display-name"] {
            let (status, body) = status_of(&app_router, "PUT", uri).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
            assert!(body.contains(APP_KEY_REFUSAL), "{body}");
        }
    }

    /// DS-R308.
    #[tokio::test]
    async fn app_keys_cannot_reach_app_data() {
        use axum::routing::{get, post};
        let looked_up = || async { "looked up" };
        let router = axum::Router::new()
            .route("/v1/pages/{id}/data", get(looked_up).delete(looked_up))
            .route("/v1/pages/{id}/data/restore", post(looked_up))
            .layer(axum::middleware::from_fn(app_key_narrowing_layer));
        let ctx = app_context(APP);
        let router = router.layer(axum::middleware::from_fn(
            move |mut req: Request<Body>, next: Next| {
                let ctx = ctx.clone();
                async move {
                    req.extensions_mut().insert(ctx);
                    next.run(req).await
                }
            },
        ));
        for (method, uri) in [
            ("GET", "/v1/pages/pg_abc/data"),
            ("GET", "/v1/pages/pg_abc/data?limit=1"),
            ("DELETE", "/v1/pages/pg_abc/data"),
            ("POST", "/v1/pages/pg_abc/data/restore"),
        ] {
            let (status, body) = status_of(&router, method, uri).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert!(body.contains(APP_KEY_REFUSAL), "{body}");
        }
    }

    #[tokio::test]
    async fn an_app_key_cannot_list_people() {
        use axum::routing::get;
        let with = |ctx: Option<AuthContext>| {
            let router = axum::Router::new()
                .route("/v1/people", get(|| async { "people" }))
                .layer(axum::middleware::from_fn(app_key_narrowing_layer));
            match ctx {
                None => router,
                Some(ctx) => router.layer(axum::middleware::from_fn(
                    move |mut req: Request<Body>, next: Next| {
                        let ctx = ctx.clone();
                        async move {
                            req.extensions_mut().insert(ctx);
                            next.run(req).await
                        }
                    },
                )),
            }
        };
        // No allowlist row exists for it: an App key is refused with the one text.
        assert!(!app_key_allows(&Method::GET, "/v1/people", APP));
        let (status, body) =
            status_of(&with(Some(app_context(APP))), "GET", "/v1/people?q=ad").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains(APP_KEY_REFUSAL), "{body}");
        // Any other key reaches the handler.
        let ordinary = with(Some(auth_with_scopes(&["runs:write"])));
        assert_eq!(
            status_of(&ordinary, "GET", "/v1/people?q=ad").await.0,
            StatusCode::OK
        );
    }
}

pub(crate) fn extract_bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Longest `Idempotency-Key` the access writes accept, in bytes.
pub const REPLAY_KEY_MAX_BYTES: usize = 255;

/// The `Idempotency-Key` of an access write, which is stored and replayed: trimmed, 1..=255 bytes,
/// each a printable ASCII character (0x21-0x7E). A missing or blank header is
/// `MissingIdempotencyKey`; anything else out of range is a 400.
pub fn require_replay_key(headers: &HeaderMap) -> Result<String, OrchestratorError> {
    let raw = headers
        .get("Idempotency-Key")
        .or_else(|| headers.get("idempotency-key"))
        .ok_or(OrchestratorError::MissingIdempotencyKey)?;
    let key = raw.as_bytes().trim_ascii();
    if key.is_empty() {
        return Err(OrchestratorError::MissingIdempotencyKey);
    }
    if key.len() > REPLAY_KEY_MAX_BYTES || !key.iter().all(|b| (0x21..=0x7e).contains(b)) {
        return Err(OrchestratorError::InvalidContract(format!(
            "Idempotency-Key must be 1 to {REPLAY_KEY_MAX_BYTES} printable ASCII characters"
        )));
    }
    Ok(String::from_utf8_lossy(key).into_owned())
}

pub fn require_idempotency_key(headers: &HeaderMap) -> Result<String, OrchestratorError> {
    headers
        .get("Idempotency-Key")
        .or_else(|| headers.get("idempotency-key"))
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or(OrchestratorError::MissingIdempotencyKey)
}
