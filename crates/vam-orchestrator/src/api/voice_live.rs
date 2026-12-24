//! `GET /v1/voice/live`: words while a person speaks
//! (`spec/features/voice-input/4-hear-live.md`). Here is the way in: the sign-in, the answers in
//! plain HTTP, and the checks on the open connection. The connection itself is
//! `crate::voice_live`.

use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{WebSocket, WebSocketUpgrade};
use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, SEC_WEBSOCKET_PROTOCOL};
use axum::http::{HeaderMap, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;
use axum::Extension;

use super::stream::{still_valid, RUN_READ_SCOPE};
use super::voice::{day_is_used_up, key_for, voice_for};
use crate::api::auth::{extract_bearer, AuthContext};
use crate::api::error::ApiError;
use crate::api::{ensure_ready, AppState};
use crate::catalog::unix_timestamp;
use crate::error::OrchestratorError;
use crate::voice_live::{self, Call, NoPlace, Refusal, MAX_MESSAGE_BYTES};
use crate::voice_use::{LiveStart, RECORDINGS_PER_MINUTE};

pub(super) const PATH: &str = "/v1/voice/live";
/// The protocol VAM speaks, and the only one it ever names in an answer.
const PROTOCOL: &str = "vam-voice.v1";
/// Before a sign-in token in the list of offered protocols: all a browser can send.
const SIGN_IN: &str = "vam-auth.";

/// The sign-in came as a protocol, but [`PROTOCOL`] was not offered beside it.
#[derive(Clone)]
pub(super) struct ProtocolMissing;

/// Moves a sign-in token from the protocol header to `Authorization`, on [`PATH`] only, before
/// any code that logs, counts or signs in sees the request (VI-R403, VI-R404).
pub(super) async fn protocol_sign_in(mut request: Request, next: Next) -> Response {
    if request.uri().path() == PATH {
        take_sign_in(&mut request);
    }
    next.run(request).await
}

fn take_sign_in(request: &mut Request) {
    let headers = request.headers_mut();
    let mut tokens: Vec<Vec<u8>> = Vec::new();
    let mut speaks_ours = false;
    for value in headers.get_all(SEC_WEBSOCKET_PROTOCOL) {
        for offered in value.as_bytes().split(|b| *b == b',') {
            let offered = offered.trim_ascii();
            match offered.split_at_checked(SIGN_IN.len()) {
                Some((mark, token)) if mark.eq_ignore_ascii_case(SIGN_IN.as_bytes()) => {
                    tokens.push(token.to_vec());
                }
                _ => speaks_ours |= offered == PROTOCOL.as_bytes(),
            }
        }
    }
    // Everything else that was offered goes too: VAM would not choose it, and it may be a token
    // in the wrong form.
    headers.remove(SEC_WEBSOCKET_PROTOCOL);
    if speaks_ours {
        headers.insert(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static(PROTOCOL));
    }
    if headers.contains_key(AUTHORIZATION) {
        return;
    }
    let [token] = &tokens[..] else { return };
    let Ok(mut bearer) = HeaderValue::from_bytes(&[b"Bearer ", &token[..]].concat()) else {
        return;
    };
    bearer.set_sensitive(true);
    headers.insert(AUTHORIZATION, bearer);
    if !speaks_ours {
        request.extensions_mut().insert(ProtocolMissing);
    }
}

fn bad_request(message: &str) -> ApiError {
    OrchestratorError::InvalidContract(message.into()).into()
}

/// The answers before the connection, in the order of VI-R405. The layers around the routes have
/// given the first of them: the limits, and the refusal of an App key.
pub(super) async fn live(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    protocol_missing: Option<Extension<ProtocolMissing>>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, ApiError> {
    let upgrade = upgrade.map_err(|_| bad_request("this address takes a WebSocket only"))?;
    if protocol_missing.is_some() {
        return Err(bad_request(
            "offer the protocol vam-voice.v1 beside the sign-in",
        ));
    }
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "HearLive", RUN_READ_SCOPE)?;
    let token = extract_bearer(&headers).ok_or(OrchestratorError::Unauthenticated)?;
    Ok(upgrade
        .protocols([PROTOCOL])
        .max_message_size(MAX_MESSAGE_BYTES)
        .max_frame_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| connection(state, auth, token, socket)))
}

async fn connection(state: AppState, auth: AuthContext, token: String, socket: WebSocket) {
    let ending = state.store.live_calls.ending();
    match admit(&state, &auth) {
        Ok(call) => {
            let user = crate::owner::resolved_owner(auth.owner_user_id()).to_string();
            let signed_in = still_valid(state.store.clone(), state.pdp.clone(), token, user);
            voice_live::run(socket, call, signed_in, ending).await;
        }
        Err(refusal) => voice_live::refuse(socket, refusal, &state.store.live_calls.clock()).await,
    }
}

/// The checks on the open connection, in the order of VI-R406. An `Ok` has a place and a row.
fn admit(state: &AppState, auth: &AuthContext) -> Result<Call, Refusal> {
    let unavailable = |error: OrchestratorError| {
        tracing::error!(%error, "a live voice call was not counted, so it was not made");
        Refusal::unavailable()
    };
    let not_ready = |problem: String| Refusal::new("voice_not_ready", problem);
    let user = auth.owner_user_id();
    let voice = voice_for(state, auth).map_err(unavailable)?;
    if let Some(problem) = voice.problem() {
        return Err(not_ready(problem.clone()));
    }
    if !voice.setting.is_live() {
        return Err(not_ready("Voice is set to recordings, not live.".into()));
    }
    // `problem` is never empty without a record.
    let record = voice.hears.record.ok_or_else(Refusal::unavailable)?;
    let key = key_for(state, user, &record)
        .map_err(unavailable)?
        .map_err(not_ready)?;
    let place = voice_live::take_place(&state.store, user).map_err(|none| match none {
        NoPlace::AlreadyOpen => Refusal::new(
            "live_already_open",
            "You are already speaking in another window or device.",
        ),
        NoPlace::ServerFull => Refusal::new(
            "live_server_full",
            "Too many people are speaking right now. Try again in a moment.",
        ),
    })?;
    let start = state.store.begin_live(user, &record, unix_timestamp());
    match start.map_err(unavailable)? {
        LiveStart::Counted { row, max_seconds } => Ok(place.start(row, max_seconds, record, key)),
        LiveStart::MinuteLimit { retry_after } => Err(Refusal {
            code: "voice_minute_limit",
            message: format!(
                "You have made {RECORDINGS_PER_MINUTE} recordings in the last minute. Try again \
                 in a moment."
            ),
            retry_after: Some(retry_after),
        }),
        LiveStart::DayLimit { retry_after } => Err(Refusal {
            code: "voice_day_limit",
            message: day_is_used_up(),
            retry_after: Some(retry_after),
        }),
    }
}
