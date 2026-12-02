//! Image drafts (I3 W6): a member with the publish right uploads a recipe, the node builds it as
//! a private draft, and `release` turns the ready image into a released one. The same checks and
//! the same builder as an installed marketplace listing; nothing here builds from a bare URL.

use axum::extract::{DefaultBodyLimit, Multipart, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use sha2::{Digest, Sha256};

use crate::api::auth::{require_idempotency_key, AuthContext};
use crate::api::error::ApiError;
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::error::OrchestratorError;
use crate::image_build::runner::{check_archive, request, BuildRequest};

/// The most a recipe archive may be, as for an installed listing.
const MAX_ARCHIVE_BYTES: usize = 8 << 20;

pub fn image_routes() -> axum::Router<AppState> {
    axum::Router::new()
        .route("/v1/images/drafts", axum::routing::post(upload_draft))
        .route(
            "/v1/images/{namespace}/{name}/{major}/release",
            axum::routing::post(release_draft),
        )
        .layer(DefaultBodyLimit::max(MAX_ARCHIVE_BYTES))
}

fn publish_right(state: &AppState, auth: &AuthContext) -> Result<(), ApiError> {
    state
        .pdp
        .authorize(auth, "PutCatalog", "catalog:write")
        .map_err(|_| {
            OrchestratorError::PermissionDenied(
                "uploading an image needs the publish right; ask an org admin to grant it".into(),
            )
            .into()
        })
}

async fn upload_draft(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    publish_right(&state, &auth)?;
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;

    let mut archive: Option<Vec<u8>> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| OrchestratorError::InvalidContract(format!("multipart read failed: {e}")))?
    {
        if archive.is_some() {
            continue;
        }
        let bytes = field.bytes().await.map_err(|e| {
            OrchestratorError::InvalidContract(format!("multipart field read failed: {e}"))
        })?;
        if !bytes.is_empty() {
            archive = Some(bytes.to_vec());
        }
    }
    let archive = archive.ok_or_else(|| {
        OrchestratorError::InvalidContract("the recipe tar.gz file field is required".into())
    })?;

    let owner = auth.owner_user_id().to_string();
    let store = state.store.clone();
    let info = tokio::task::spawn_blocking(move || {
        let info = check_archive(&archive).map_err(OrchestratorError::InvalidContract)?;
        let digest = format!(
            "sha256:{}",
            Sha256::digest(&archive)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        store.put_image_draft(&info.urn, &info.version, &digest, &archive, &owner)?;
        Ok::<_, OrchestratorError>((info, archive))
    })
    .await
    .map_err(|e| OrchestratorError::Core(format!("image upload task failed: {e}")))??;
    let (info, archive) = info;

    request(
        BuildRequest {
            urn: info.urn.clone(),
            archive,
            name: String::new(),
            version: String::new(),
        },
        &info.name,
        &info.version,
    );
    let body = serde_json::json!({
        "image": info.name,
        "version": info.version,
        "state": "draft",
        "message": format!(
            "draft accepted; the node is building it. Watch status.images for `{}` to reach ready, then run `vam image release {}`",
            info.name, info.name
        ),
    });
    Ok(json_http_response(StatusCode::ACCEPTED, body.to_string()))
}

async fn release_draft(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((namespace, name, major)): Path<(String, String, u32)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    publish_right(&state, &auth)?;
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;
    let short = format!("{namespace}/{name}");
    let image = format!("{short}:{major}");
    let (urn, version, owner) = state
        .store
        .find_image_draft(&short, major)?
        .ok_or_else(|| OrchestratorError::NotFound(format!("no draft of image `{image}`")))?;
    if owner != auth.owner_user_id() && !auth.has_users_admin() {
        return Err(OrchestratorError::PermissionDenied(format!(
            "image `{image}` is another member's draft"
        ))
        .into());
    }
    let ready = crate::node_base::report_images()
        .iter()
        .any(|i| i.name == image && i.state == "ready");
    if !ready {
        let state_now = crate::node_base::report_images()
            .into_iter()
            .find(|i| i.name == image)
            .map_or_else(|| "not held by this node".to_string(), |i| i.state);
        return Err(OrchestratorError::Conflict(format!(
            "image `{image}` is not ready ({state_now}); release it once status.images shows ready"
        ))
        .into());
    }
    state
        .store
        .release_image_draft(&urn, &version, auth.owner_user_id(), "")?;
    let body = serde_json::json!({ "image": image, "version": version, "state": "released" });
    Ok(json_http_response(StatusCode::OK, body.to_string()))
}
