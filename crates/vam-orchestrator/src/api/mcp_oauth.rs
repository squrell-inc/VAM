//! Member-facing OAuth discovery and client registration for remote MCP servers:
//! `POST /v1/mcp/oauth/discover` and `POST /v1/mcp/oauth/register`.
//!
//! The web build cannot read a provider's OAuth metadata or register a client itself: most
//! providers send no CORS headers. The node does it for the member, through the same guarded
//! fetcher the connector discovery uses (public addresses only, pinned, no redirects, no proxy,
//! bounded in size and time). Nothing is stored here: the answers go back to the member, whose
//! app then saves the connection and sends the browser to the provider. The registration endpoint
//! is read from the provider's metadata, never taken from the caller, and the redirect URL must be
//! the app's (see [`crate::connector_client::app_or_web_redirect_allowed`]).

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::{post, MethodRouter};
use serde::Deserialize;

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::rate_limit::{self, Refusal};
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::connector_client::app_or_web_redirect_allowed;
use crate::connector_discovery::{self as discovery, DiscoveryError, GuardedFetcher};
use crate::error::OrchestratorError;

const SCOPE: &str = "secrets:write";
const DEFAULT_CLIENT_NAME: &str = "Squrell VAM";
const MAX_CLIENT_NAME: usize = 64;
const MAX_SCOPES: usize = 32;
const MAX_SCOPE_LEN: usize = 128;

/// Outbound reads one member may start per window. Each call makes up to a handful of requests to a
/// host the member named, so it is limited separately from the key's own bucket.
const WINDOW: Duration = Duration::from_secs(60);
const PER_WINDOW: usize = 12;

pub fn discover_route() -> MethodRouter<AppState> {
    post(discover)
}

pub fn register_route() -> MethodRouter<AppState> {
    post(register)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiscoverRequest {
    pub mcp_url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegisterRequest {
    pub mcp_url: String,
    pub redirect_uri: String,
    #[serde(default)]
    pub client_name: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
}

fn limiter() -> &'static Mutex<HashMap<String, VecDeque<Instant>>> {
    static L: OnceLock<Mutex<HashMap<String, VecDeque<Instant>>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Takes one slot of `user`'s window, or says how long until one is free.
fn take_slot(user: &str, now: Instant) -> Result<(), Refusal> {
    let mut all = limiter().lock().unwrap_or_else(|e| e.into_inner());
    if all.len() > 10_000 {
        all.retain(|_, q| q.back().is_some_and(|t| now.duration_since(*t) < WINDOW));
    }
    let q = all.entry(user.to_string()).or_default();
    while q.front().is_some_and(|t| now.duration_since(*t) >= WINDOW) {
        q.pop_front();
    }
    if let (true, Some(first)) = (q.len() >= PER_WINDOW, q.front().copied()) {
        let wait = WINDOW.saturating_sub(now.duration_since(first));
        return Err(Refusal {
            reason: rate_limit::REASON_MCP_OAUTH,
            retry_after_secs: wait.as_secs().max(1),
        });
    }
    q.push_back(now);
    Ok(())
}

fn parse<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, OrchestratorError> {
    serde_json::from_str(body)
        .map_err(|_| OrchestratorError::InvalidContract("invalid request body".into()))
}

/// Discovery's two failures as the API's: the provider's metadata being unusable is the caller's
/// 409, the provider being unreachable is a retryable 502 that names the host and the step.
fn api_error(e: DiscoveryError) -> OrchestratorError {
    match e {
        DiscoveryError::Unreachable(why) => OrchestratorError::Mcp(format!(
            "could not read the provider's OAuth metadata: {why}"
        )),
        DiscoveryError::Unsuitable(why) => OrchestratorError::Conflict(why),
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, DiscoveryError> + Send + 'static,
) -> Result<T, OrchestratorError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| OrchestratorError::Core("provider discovery task failed".into()))?
        .map_err(api_error)
}

async fn discover(
    State(state): State<AppState>,
    auth: AuthContext,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "DiscoverMcpOauth", SCOPE)?;
    let req: DiscoverRequest = parse(&body)?;
    if let Err(r) = take_slot(auth.owner_user_id(), Instant::now()) {
        return Ok(rate_limit::refuse(&r));
    }
    let url = req.mcp_url.trim().to_string();
    let found = blocking(move || discovery::discover_for_client(&url, &GuardedFetcher)).await?;
    let e = &found.endpoints;
    Ok(json_http_response(
        axum::http::StatusCode::OK,
        serde_json::json!({
            "resource": found.resource,
            "authorizationServer": e.issuer,
            "authorizationEndpoint": e.authorize_endpoint,
            "tokenEndpoint": e.token_endpoint,
            "revocationEndpoint": e.revocation_endpoint,
            "scopesSupported": found.scopes_supported,
            "registrationSupported": found.registration_supported,
            "cimdSupported": found.cimd_supported,
        })
        .to_string(),
    )
    .into_response())
}

async fn register(
    State(state): State<AppState>,
    auth: AuthContext,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state
        .pdp
        .authorize(&auth, "RegisterMcpOauthClient", SCOPE)?;
    let req: RegisterRequest = parse(&body)?;
    let bad = |what: &str| OrchestratorError::InvalidContract(format!("register: {what}"));
    if !app_or_web_redirect_allowed(&req.redirect_uri) {
        return Err(bad(
            "`redirectUri` must be the app's: `squrell://oauth`, `http://127.0.0.1:<port>/<path>` or this node's web callback",
        )
        .into());
    }
    let name = match req.client_name.as_deref().map(str::trim) {
        None | Some("") => DEFAULT_CLIENT_NAME.to_string(),
        Some(n) if n.chars().count() <= MAX_CLIENT_NAME && !n.chars().any(char::is_control) => {
            n.to_string()
        }
        Some(_) => return Err(bad("`clientName` is too long or holds control characters").into()),
    };
    if req.scopes.len() > MAX_SCOPES
        || req.scopes.iter().any(|s| {
            s.is_empty()
                || s.len() > MAX_SCOPE_LEN
                || s.chars().any(|c| c.is_whitespace() || c.is_control())
        })
    {
        return Err(bad("`scopes` must be at most 32 tokens without spaces").into());
    }
    if let Err(r) = take_slot(auth.owner_user_id(), Instant::now()) {
        return Ok(rate_limit::refuse(&r));
    }
    let (url, redirect, scopes) = (
        req.mcp_url.trim().to_string(),
        req.redirect_uri.clone(),
        req.scopes.clone(),
    );
    let client_id = blocking(move || {
        discovery::register_client(&url, &redirect, &name, &scopes, &GuardedFetcher)
    })
    .await?;
    Ok(json_http_response(
        axum::http::StatusCode::OK,
        serde_json::json!({
            "clientId": client_id,
            "redirectUri": req.redirect_uri,
            "registrationMethod": "dcr",
        })
        .to_string(),
    )
    .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_refuses_the_thirteenth_call_and_frees_a_slot_later() {
        let t0 = Instant::now();
        for i in 0..PER_WINDOW {
            assert!(take_slot("user-window", t0 + Duration::from_millis(i as u64)).is_ok());
        }
        let r = take_slot("user-window", t0 + Duration::from_secs(1)).unwrap_err();
        assert_eq!(r.reason, rate_limit::REASON_MCP_OAUTH);
        assert!(r.retry_after_secs >= 58 && r.retry_after_secs <= 60);
        // Another member is not affected.
        assert!(take_slot("user-other", t0).is_ok());
        assert!(take_slot("user-window", t0 + WINDOW + Duration::from_secs(1)).is_ok());
    }

    use crate::api::auth::ControlPlanePdp;
    use crate::api::{bootstrap_api_key_if_empty, router, AppState};
    use crate::connector_discovery::test_seam;
    use crate::keys::default_scopes_for_role;
    use crate::manager::SessionManager;
    use crate::secrets::SecretsVault;
    use crate::users::UserRole;
    use crate::workflow::SqliteWorkflowStore;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt as _;
    use serde_json::{json, Value};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use tower::ServiceExt;

    fn app() -> axum::Router {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        bootstrap_api_key_if_empty(&store, Some("operator-secret".into())).unwrap();
        store
            .create_user_with_role("ada", "ada", UserRole::Member)
            .unwrap();
        store
            .create_api_key_owned(
                "ada-key",
                "ada",
                "member-secret",
                "User::\"ada\"",
                &default_scopes_for_role(UserRole::Member),
                "ada",
            )
            .unwrap();
        let (manager, _rx) = SessionManager::new(
            store.clone(),
            Arc::new(vam_core::CidAllocator::default()),
            Arc::new(|_vm_id, _cid| -> Box<dyn vam_core::Vmm> { unreachable!("no VM here") }),
        );
        router(AppState {
            store: store.clone(),
            vault: SecretsVault::for_tests(store),
            manager,
            pdp: Arc::new(ControlPlanePdp::new().unwrap()),
            listen_addr: "127.0.0.1:0".into(),
            draining: Arc::new(AtomicBool::new(false)),
            ready: Arc::new(AtomicBool::new(true)),
            e2e_mock_scripts: false,
        })
    }

    async fn post_json(
        app: &axum::Router,
        uri: &str,
        key: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut b = Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json");
        if let Some(k) = key {
            b = b.header("authorization", format!("Bearer {k}"));
        }
        let res = app
            .clone()
            .oneshot(b.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        (
            status,
            serde_json::from_str(&text).unwrap_or(json!({ "raw": text })),
        )
    }

    /// A provider on its own host names, so no test shares an answer. `register`: offers DCR.
    fn provider(tag: &str, register: bool) -> String {
        let mcp = format!("https://mcp.{tag}.example/mcp");
        test_seam::answer(
            &format!("https://mcp.{tag}.example/.well-known/oauth-protected-resource/mcp"),
            Some(
                json!({ "resource": mcp, "authorization_servers": [format!("https://auth.{tag}.example")] }),
            ),
        );
        let mut meta = json!({
            "issuer": format!("https://auth.{tag}.example"),
            "authorization_endpoint": format!("https://auth.{tag}.example/authorize"),
            "token_endpoint": format!("https://auth.{tag}.example/token"),
            "code_challenge_methods_supported": ["S256"],
            "scopes_supported": ["read"],
        });
        if register {
            meta["registration_endpoint"] = json!(format!("https://auth.{tag}.example/register"));
        }
        test_seam::answer(
            &format!("https://auth.{tag}.example/.well-known/oauth-authorization-server"),
            Some(meta),
        );
        mcp
    }

    #[tokio::test]
    async fn a_member_discovers_a_providers_endpoints_and_anonymous_calls_are_refused() {
        let app = app();
        let mcp = provider("disc1", true);
        let (s, b) = post_json(
            &app,
            "/v1/mcp/oauth/discover",
            Some("member-secret"),
            json!({ "mcpUrl": mcp }),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{b}");
        assert_eq!(
            b["authorizationEndpoint"],
            "https://auth.disc1.example/authorize"
        );
        assert_eq!(b["tokenEndpoint"], "https://auth.disc1.example/token");
        assert_eq!(b["registrationSupported"], true);
        assert_eq!(b["scopesSupported"], json!(["read"]));
        // The provider's registration endpoint is not handed out: registration is the node's.
        assert!(b.get("registrationEndpoint").is_none());
        let (s, _) = post_json(
            &app,
            "/v1/mcp/oauth/discover",
            None,
            json!({ "mcpUrl": mcp }),
        )
        .await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        // A URL that is not an https DNS name is the caller's mistake, not a fetch.
        let (s, b) = post_json(
            &app,
            "/v1/mcp/oauth/discover",
            Some("member-secret"),
            json!({ "mcpUrl": "http://127.0.0.1/mcp" }),
        )
        .await;
        assert_eq!(s, StatusCode::CONFLICT, "{b}");
        // An unknown field is refused.
        let (s, _) = post_json(
            &app,
            "/v1/mcp/oauth/discover",
            Some("member-secret"),
            json!({ "mcpUrl": mcp, "registrationEndpoint": "https://x.example/r" }),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn an_unreachable_provider_is_a_retryable_error_that_names_the_host() {
        let app = app();
        test_seam::answer(
            "https://mcp.gone1.example/.well-known/oauth-protected-resource/mcp",
            None,
        );
        test_seam::answer(
            "https://mcp.gone1.example/.well-known/oauth-protected-resource",
            None,
        );
        let (s, b) = post_json(
            &app,
            "/v1/mcp/oauth/discover",
            Some("member-secret"),
            json!({ "mcpUrl": "https://mcp.gone1.example/mcp" }),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_GATEWAY, "{b}");
        assert_eq!(b["retryable"], true);
        assert!(b.to_string().contains("mcp.gone1.example"), "{b}");
    }

    #[tokio::test]
    async fn registration_returns_a_client_id_and_posts_only_to_the_providers_own_endpoint() {
        let app = app();
        let mcp = provider("reg1", true);
        test_seam::answer(
            "POST https://auth.reg1.example/register",
            Some(json!({ "client_id": "cid-reg1", "client_secret": "never-returned" })),
        );
        let (s, b) = post_json(
            &app,
            "/v1/mcp/oauth/register",
            Some("member-secret"),
            json!({ "mcpUrl": mcp, "redirectUri": "squrell://oauth", "scopes": ["read"] }),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{b}");
        assert_eq!(b["clientId"], "cid-reg1");
        assert_eq!(b["registrationMethod"], "dcr");
        assert!(!b.to_string().contains("never-returned"));
    }

    #[tokio::test]
    async fn registration_refuses_a_foreign_redirect_a_provider_without_dcr_and_bad_fields() {
        let app = app();
        let mcp = provider("reg2", true);
        for redirect in [
            "https://evil.example/cb",
            "http://localhost:3000/oauth/callback",
            "",
        ] {
            let (s, b) = post_json(
                &app,
                "/v1/mcp/oauth/register",
                Some("member-secret"),
                json!({ "mcpUrl": mcp, "redirectUri": redirect }),
            )
            .await;
            assert_eq!(s, StatusCode::BAD_REQUEST, "{redirect}: {b}");
        }
        let (s, _) = post_json(
            &app,
            "/v1/mcp/oauth/register",
            Some("member-secret"),
            json!({ "mcpUrl": mcp, "redirectUri": "squrell://oauth", "scopes": ["a b"] }),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        let (s, _) = post_json(&app, "/v1/mcp/oauth/register", Some("member-secret"), json!({ "mcpUrl": mcp, "redirectUri": "squrell://oauth", "clientName": "x".repeat(65) })).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        let nodcr = provider("reg3", false);
        let (s, b) = post_json(
            &app,
            "/v1/mcp/oauth/register",
            Some("member-secret"),
            json!({ "mcpUrl": nodcr, "redirectUri": "squrell://oauth" }),
        )
        .await;
        assert_eq!(s, StatusCode::CONFLICT, "{b}");
        // The caller cannot name a registration endpoint.
        let (s, _) = post_json(&app, "/v1/mcp/oauth/register", Some("member-secret"), json!({ "mcpUrl": mcp, "redirectUri": "squrell://oauth", "registrationEndpoint": "https://evil.example/r" })).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }
}
