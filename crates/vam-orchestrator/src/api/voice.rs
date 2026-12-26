//! Voice HTTP: `GET` and `PUT /v1/node/voice`, `POST /v1/voice/transcribe` and
//! `POST /v1/voice/fix` (`spec/features/voice-input/`, VI1 and VI2).
//!
//! The sound, the words and what is read from a thread live in memory for the call only: nothing
//! here logs, stores or traces them (VI-R15, VI-R212).

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use secrecy::SecretString;
use tokio::time::{timeout_at, Instant};
use vam_inference::voice::fix::{Answer, ChatCall};
use vam_inference::voice::{self, wav, HearFailure, Heard};
use vam_spec::v1::{
    NodeVoice, PutNodeVoiceRequest, VoiceFixRequest, VoiceFixed, VoiceTotals, VoiceTranscript,
};

use super::page_calls::reply_response;
use crate::api::auth::{require_idempotency_key, AuthContext};
use crate::api::error::{parse_json_body, ApiError};
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::catalog::unix_timestamp;
use crate::error::OrchestratorError;
use crate::model_records::ModelRow;
use crate::node_voice::{is_mock, missing_key, VoiceSetting, HEAR_AS_CHAT, HEAR_AS_LIVE};
use crate::page_calls::Reply;
use crate::secrets::SecretsVault;
use crate::voice_fix::{self, KnownSecrets, ThreadPlace};
use crate::voice_use::{
    FixStart, HearingStart, FIXES_PER_DAY, RECORDINGS_PER_MINUTE, SECONDS_PER_DAY,
};

pub fn node_voice_route() -> axum::routing::MethodRouter<AppState> {
    get(get_node_voice).put(put_node_voice)
}

pub fn transcribe_route() -> axum::routing::MethodRouter<AppState> {
    post(transcribe).layer(DefaultBodyLimit::max(wav::MAX_BODY_BYTES))
}

pub fn fix_route() -> axum::routing::MethodRouter<AppState> {
    post(fix)
}

/// The setting as it is for this caller now.
pub(super) struct Voice {
    pub(super) setting: VoiceSetting,
    pub(super) hears: ModelForCaller,
    /// The model that takes recordings, when it is not the one that hears: while `hearAs` is
    /// `live` (VI-R419).
    records: Option<ModelForCaller>,
}

pub(super) struct ModelForCaller {
    pub(super) record: Option<ModelRow>,
    problem: Option<String>,
}

impl Voice {
    /// Why voice is not ready; `None` means that every chosen model can be used.
    pub(super) fn problem(&self) -> Option<&String> {
        let records = self.records.as_ref();
        (self.hears.problem.as_ref()).or_else(|| records.and_then(|m| m.problem.as_ref()))
    }

    /// The model a recording goes to, whatever the live one is doing (VI-R402).
    fn for_recordings(self) -> ModelForCaller {
        self.records.unwrap_or(self.hears)
    }
}

pub(super) fn voice_for(state: &AppState, auth: &AuthContext) -> Result<Voice, OrchestratorError> {
    let setting = state.store.node_voice()?;
    let find = |id: &str| record_and_key(state, auth, id);
    let mocks = state.e2e_mock_scripts;
    let (record, has_key) = find(&setting.hear_model)?;
    let hears = ModelForCaller {
        problem: setting.problem(record.as_ref(), mocks, has_key),
        record,
    };
    let records = if setting.is_live() {
        let (record, has_key) = find(&setting.record_model)?;
        Some(ModelForCaller {
            problem: setting.record_problem(record.as_ref(), mocks, has_key),
            record,
        })
    } else {
        None
    };
    Ok(Voice {
        setting,
        hears,
        records,
    })
}

/// The effective record with this id, and whether the caller has the key of its provider.
fn record_and_key(
    state: &AppState,
    auth: &AuthContext,
    id: &str,
) -> Result<(Option<ModelRow>, bool), OrchestratorError> {
    let record = state.store.effective_model(id)?;
    let has_key = match &record {
        Some(r) => state
            .vault
            .has_secret_for_caller(auth.owner_user_id(), &r.secret_ref)?,
        None => false,
    };
    Ok((record, has_key))
}

/// The provider's key for this caller, none for a scripted one; `Err` holds the problem of a key
/// that was removed since the setting was checked, or whose key type has no plain value.
pub(super) fn provider_key(
    state: &AppState,
    auth: &AuthContext,
    record: &ModelRow,
) -> Result<Result<Option<SecretString>, String>, OrchestratorError> {
    key_for(&state.vault, auth.owner_user_id(), record)
}

fn key_for(
    vault: &SecretsVault,
    user: &str,
    record: &ModelRow,
) -> Result<Result<Option<SecretString>, String>, OrchestratorError> {
    if is_mock(record) {
        return Ok(Ok(None));
    }
    match vault.decrypt_plain_value(Some(user), &record.secret_ref) {
        Ok(key) => Ok(Ok(Some(key))),
        Err(OrchestratorError::NotFound(_)) => Ok(Err(missing_key(&record.provider))),
        Err(OrchestratorError::PermissionDenied(reason)) => Ok(Err(reason)),
        Err(e) => Err(e),
    }
}

/// Every field is written, a false and an empty one too; `last30Days` only for a caller who may
/// change the setting.
fn answer_node_voice(state: &AppState, auth: &AuthContext) -> Result<Response, ApiError> {
    let voice = voice_for(state, auth)?;
    let may_change = state
        .pdp
        .authorize_model_change(auth, "PutNodeVoice")
        .is_ok();
    let last_30_days = match may_change {
        true => {
            let (seconds, cost_micro) = state.store.voice_last_30_days(unix_timestamp())?;
            Some(VoiceTotals {
                seconds,
                cost_micro,
            })
        }
        false => None,
    };
    let problem = voice.problem().cloned();
    let body = NodeVoice {
        enabled: voice.setting.enabled,
        hear_model: voice.setting.hear_model,
        hear_as: voice.setting.hear_as,
        fix_model: voice.setting.fix_model,
        record_model: voice.setting.record_model,
        ready: problem.is_none(),
        problem: problem.unwrap_or_default(),
        max_seconds: wav::MAX_SECONDS,
        last_30_days,
    };
    answer_whole("vam.v1.NodeVoice", &body)
}

fn answer_whole<T: prost::Message>(name: &str, body: &T) -> Result<Response, ApiError> {
    let json = vam_spec::encoding::proto_to_json_with_defaults(name, body)
        .map_err(OrchestratorError::Core)?;
    Ok(json_http_response(StatusCode::OK, json))
}

async fn get_node_voice(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Response, ApiError> {
    state.pdp.authorize(&auth, "GetNodeVoice", "node:read")?;
    answer_node_voice(&state, &auth)
}

/// The parser does not say which field has the wrong type, so the 400 is made to (VI-R6).
fn parse_put_voice(body: &str) -> Result<PutNodeVoiceRequest, ApiError> {
    parse_json_body("vam.v1.PutNodeVoiceRequest", body).map_err(|mut error: ApiError| {
        let body: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
        let wrong = ["enabled", "hearModel", "hearAs", "fixModel", "recordModel"]
            .into_iter()
            .find(|field| match &body[*field] {
                serde_json::Value::Null => false,
                value if *field == "enabled" => !value.is_boolean(),
                value => !value.is_string(),
            });
        if let Some(field) = wrong {
            error.message = format!("{field}: {}", error.message);
        }
        error
    })
}

async fn put_node_voice(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize_model_change(&auth, "PutNodeVoice")?;
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;
    let request = parse_put_voice(&body)?;
    let required = |field: &str| OrchestratorError::InvalidContract(format!("{field} is required"));
    if request.hear_as.is_empty() {
        return Err(required("hearAs").into());
    }
    let live = request.hear_as == HEAR_AS_LIVE;
    let setting = VoiceSetting {
        enabled: request.enabled.ok_or_else(|| required("enabled"))?,
        hear_model: request.hear_model,
        hear_as: request.hear_as,
        fix_model: request.fix_model,
        // Only live needs one (VI-R419).
        record_model: match live {
            true => request.record_model,
            false => String::new(),
        },
    };
    setting.validate(&state.store.effective_models()?, state.e2e_mock_scripts)?;
    state
        .store
        .put_node_voice(auth.owner_user_id(), &setting, unix_timestamp())?;
    answer_node_voice(&state, &auth)
}

fn refuse(status: u16, code: &str, error_code: &str, message: impl Into<String>) -> Response {
    reply_response(Reply::error(status, code, error_code, message))
}

fn not_ready(problem: String) -> Response {
    refuse(412, "FailedPrecondition", "voice_not_ready", problem)
}

fn too_long() -> Response {
    refuse(
        413,
        "ResourceExhausted",
        "recording_too_long",
        "The recording is longer than 5 minutes.",
    )
}

pub(super) fn day_is_used_up() -> String {
    let minutes = SECONDS_PER_DAY / 60;
    format!("You have used your {minutes} minutes of voice for today.")
}

fn over_limit(error_code: &str, message: String, retry_after: u64) -> Response {
    reply_response(
        Reply::error(429, "ResourceExhausted", error_code, message).retry_after(retry_after),
    )
}

/// 502, or 504 when the provider was too slow. Neither is `retryable`: a client must not send a
/// recording again by itself, because the first may have been paid for.
fn provider_failed(failure: HearFailure, provider: &str) -> Response {
    let message = failure.message(provider);
    let reply = match failure {
        HearFailure::TooSlow => Reply::error(504, "DeadlineExceeded", "voice_too_slow", message),
        _ => Reply::error(502, "Unavailable", "voice_provider_failed", message),
    };
    reply_response(reply.with("retryable", false.into()))
}

/// The checks run in the order of VI-R9 and the provider is called only after the last.
async fn transcribe(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(address): Query<HashMap<String, String>>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state
        .pdp
        .authorize(&auth, "TranscribeVoice", "runs:write")?;
    let user = auth.owner_user_id();
    let voice = voice_for(&state, &auth)?;
    let live = voice.setting.is_live();
    let as_chat = voice.setting.hear_as == HEAR_AS_CHAT;
    let model = voice.for_recordings();
    let record = match (model.problem, model.record) {
        (Some(problem), _) => return Ok(not_ready(problem)),
        (None, Some(record)) => record,
        // `problem` is never empty without a record.
        (None, None) => return Err(OrchestratorError::StorageUnavailable.into()),
    };
    let bad = "This is not a WAV recording with one channel of 16 kHz, 16-bit sound.";
    let body = match body {
        Ok(body) => body,
        Err(e) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => return Ok(too_long()),
        Err(_) => return Ok(refuse(400, "InvalidArgument", "bad_recording", bad)),
    };
    let sound = match wav::sound(&body) {
        // A view of the same bytes, so the call below can own it.
        Ok(sound) => body.slice_ref(sound),
        Err(wav::WavProblem::TooLong) => return Ok(too_long()),
        Err(wav::WavProblem::Bad) => {
            return Ok(refuse(400, "InvalidArgument", "bad_recording", bad))
        }
        Err(wav::WavProblem::Empty) => {
            return Ok(refuse(
                400,
                "InvalidArgument",
                "empty_recording",
                "There is no sound in this recording.",
            ))
        }
    };
    let seconds = wav::seconds(&sound);
    // Only a chat model that hears gets the thread; with any other the ids do nothing (VI-R209).
    let listens = if as_chat {
        let id = |name| address.get(name).map_or("", String::as_str);
        let ids = match thread_ids(id("spaceId"), id("threadId")) {
            Ok(ids) => ids,
            Err(refusal) => return Ok(refusal),
        };
        match readable_thread(&state, &auth, ids).await? {
            Ok(place) => Listens::AsChat {
                owner: user.to_string(),
                place,
            },
            Err(refusal) => return Ok(refusal),
        }
    } else {
        Listens::ToRecording
    };
    let key = match provider_key(&state, &auth, &record)? {
        Ok(key) => key,
        Err(problem) => return Ok(not_ready(problem)),
    };
    let now = unix_timestamp();
    let begin = |uncounted| {
        let store = &state.store;
        store.begin_hearing(user, &record, seconds.into(), now, uncounted)
    };
    let start = match live {
        true => state.store.live_calls.excusing(user, now, begin),
        false => begin([None; 2]),
    }
    .map_err(|error| {
        tracing::error!(%error, "a voice call was not counted, so it was not made");
        OrchestratorError::StorageUnavailable
    })?;
    let row = match start {
        HearingStart::Counted(row) => row,
        HearingStart::MinuteLimit { retry_after } => {
            return Ok(over_limit(
                "voice_minute_limit",
                format!(
                    "You can send {RECORDINGS_PER_MINUTE} recordings a minute. Try again in \
                     {retry_after} seconds."
                ),
                retry_after,
            ))
        }
        HearingStart::DayLimit { left, retry_after } => {
            let message = if left > 0 {
                format!("This recording is longer than the {left} seconds you have left today.")
            } else {
                day_is_used_up()
            };
            return Ok(over_limit("voice_day_limit", message, retry_after));
        }
    };
    let provider = record.provider.clone();
    // On its own task: when the caller leaves, the call is still finished and counted (VI-R14).
    let call = tokio::spawn(hear_and_count(
        state, row, record, key, sound, seconds, listens,
    ));
    let heard = call.await.unwrap_or(Err(HearFailure::Lost));
    match heard {
        Ok(heard) => answer_whole(
            "vam.v1.VoiceTranscript",
            &VoiceTranscript {
                text: heard.text,
                seconds,
                fixed: heard.fixed,
            },
        ),
        Err(failure) => Ok(provider_failed(failure, &provider)),
    }
}

/// The only thing the log learns about a failed call (VI-R15).
pub(crate) fn log_failure(record: &ModelRow, failure: &HearFailure) {
    tracing::warn!(
        model_id = %record.id,
        provider = %record.provider,
        kind = failure.kind(),
        status = failure.status(),
        "a voice call failed"
    );
}

/// How the model of a recording is asked.
enum Listens {
    ToRecording,
    /// As a chat model, which gets the thread too and fixes the words itself (VI-R209).
    AsChat {
        owner: String,
        place: Option<ThreadPlace>,
    },
}

async fn hear_and_count(
    state: AppState,
    row: i64,
    record: ModelRow,
    key: Option<SecretString>,
    sound: Bytes,
    seconds: i32,
    listens: Listens,
) -> Result<Heard, HearFailure> {
    let store = &state.store;
    let target = store.voice_target();
    let nonce = crate::host_tools::new_fence_nonce();
    let as_chat = matches!(listens, Listens::AsChat { .. });
    let heard = match listens {
        Listens::ToRecording => {
            let (provider, model) = (&record.provider, &record.model_name);
            voice::hear(&target, provider, model, key.as_ref(), &sound).await
        }
        Listens::AsChat { owner, place } => {
            let thread = thread_for_hearing(&state, owner, place).await;
            let call = ChatCall {
                entry: &shared_entry(&state, &record),
                key: key.as_ref(),
                nonce: nonce.as_str(),
                thread: &thread,
            };
            voice::fix::hear_as_chat(&target, &call, &sound).await
        }
    };
    let saved = match &heard {
        Ok(heard) => store.finish_hearing(row, &record, seconds.into(), heard.tokens),
        Err(failure) => {
            log_failure(&record, failure);
            if failure.surely_free() {
                store.free_hearing(row)
            } else {
                Ok(())
            }
        }
    };
    if let Err(error) = saved {
        tracing::error!(model_id = %record.id, %error, "the count of a voice call was not saved");
    }
    match heard {
        Ok(heard) if as_chat => Ok(only_your_words(heard, nonce.as_str()).await),
        heard => heard,
    }
}

/// The thread for a chat model that hears. Hearing goes on without one: a vault that can't be read
/// means that nothing could be masked, so then nothing is sent.
async fn thread_for_hearing(state: &AppState, owner: String, place: Option<ThreadPlace>) -> String {
    let Some(place) = place else {
        return String::new();
    };
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        KnownSecrets::of(&state.vault, &owner)
            .map(|secrets| voice_fix::thread_material(&state.store, &place, &secrets))
    })
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or_default()
}

/// The answer of a chat model that hears as a person gets it: a text without a word is silence, and
/// fixed words stay only when they are still the heard ones (VI-R210).
async fn only_your_words(heard: Heard, nonce: &str) -> Heard {
    if !voice_fix::has_a_word(&heard.text) {
        return Heard {
            text: String::new(),
            fixed: None,
            ..heard
        };
    }
    // The check is slow on a text longer than a person may have fixed.
    let checkable = heard.text.chars().count() <= voice_fix::MAX_TEXT_CHARS;
    let fixed = match heard.fixed {
        Some(fixed) if checkable && !fixed.contains(nonce) => {
            let said = heard.text.clone();
            let check = move || voice_fix::still_your_words(&said, &fixed).then_some(fixed);
            tokio::task::spawn_blocking(check).await.unwrap_or(None)
        }
        _ => None,
    };
    Heard { fixed, ..heard }
}

/// What a fix came to. None of these is an error for the person (VI-R205).
enum FixOutcome {
    Fixed(String),
    Same,
    Kept(&'static str),
}

const NOT_YOUR_WORDS: FixOutcome = FixOutcome::Kept("not_your_words");
const FAILED: FixOutcome = FixOutcome::Kept("failed");
const SECRET: FixOutcome = FixOutcome::Kept("secret");

fn bad_request(error_code: &str, message: impl Into<String>) -> Response {
    refuse(400, "InvalidArgument", error_code, message)
}

/// The two ids of a thread, both or neither; an empty id counts as left out.
#[allow(clippy::result_large_err)]
fn thread_ids(space_id: &str, thread_id: &str) -> Result<Option<(String, String)>, Response> {
    let bad = |why| Err(bad_request("bad_thread", why));
    match (space_id.is_empty(), thread_id.is_empty()) {
        (true, true) => Ok(None),
        // Blanks would come out as the id of the main thread.
        (false, false) if thread_id.trim().is_empty() => bad("threadId is not the id of a thread."),
        (false, false) => match vam_storage::sanitize_thread_id(thread_id) {
            Ok(thread_id) => Ok(Some((space_id.to_string(), thread_id))),
            Err(_) => bad("threadId is not the id of a thread."),
        },
        _ => bad("spaceId and threadId go together."),
    }
}

/// The text and the thread of a request to fix, or its 400.
#[allow(clippy::result_large_err)]
fn parse_fix(
    body: Result<Bytes, BytesRejection>,
) -> Result<(String, Option<(String, String)>), Response> {
    let bad = |why: String| bad_request("bad_text", why);
    let unreadable = || bad("This is not a request to fix a text.".to_string());
    let body = body.map_err(|_| unreadable())?;
    let body = std::str::from_utf8(&body).map_err(|_| unreadable())?;
    let request: VoiceFixRequest =
        parse_json_body("vam.v1.VoiceFixRequest", body).map_err(|_: ApiError| unreadable())?;
    if request.text.chars().count() > voice_fix::MAX_TEXT_CHARS {
        return Err(bad(format!(
            "The text is longer than {} characters.",
            voice_fix::MAX_TEXT_CHARS
        )));
    }
    if !voice_fix::has_a_word(&request.text) {
        return Err(bad("There is no word in this text.".to_string()));
    }
    let thread = thread_ids(&request.space_id, &request.thread_id)?;
    Ok((request.text, thread))
}

/// The thread when this caller may read it, or the 404.
async fn readable_thread(
    state: &AppState,
    auth: &AuthContext,
    ids: Option<(String, String)>,
) -> Result<Result<Option<ThreadPlace>, Response>, ApiError> {
    let Some((space_id, thread_id)) = ids else {
        return Ok(Ok(None));
    };
    let (store, owner) = (state.store.clone(), auth.owner_user_id().to_string());
    let place = tokio::task::spawn_blocking(move || {
        voice_fix::readable_thread(&store, &owner, &space_id, &thread_id)
    })
    .await
    .map_err(|e| OrchestratorError::Core(format!("thread read task: {e}")))?;
    match place {
        Ok(place) => Ok(Ok(Some(place))),
        Err(OrchestratorError::NotFound(_)) => Ok(Err(refuse(
            404,
            "NotFound",
            "thread_not_found",
            "This thread was not found.",
        ))),
        Err(e) => Err(e.into()),
    }
}

/// The checks run in the order of VI-R200 and the provider is called only after the last.
async fn fix(
    State(state): State<AppState>,
    auth: AuthContext,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, ApiError> {
    // The whole request is here, so the time starts now (VI-R205).
    let deadline = Instant::now() + state.store.voice_target().fix_time_limit;
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "FixVoice", "runs:write")?;
    let setting = state.store.node_voice()?;
    let (record, has_key) = record_and_key(&state, &auth, &setting.fix_model)?;
    let problem = setting.fix_problem(record.as_ref(), state.e2e_mock_scripts, has_key);
    let record = match (problem, record) {
        (Some(problem), _) => return Ok(not_ready(problem)),
        (None, Some(record)) => record,
        // `problem` is never empty without a record.
        (None, None) => return Err(OrchestratorError::StorageUnavailable.into()),
    };
    let (text, ids) = match parse_fix(body) {
        Ok(request) => request,
        Err(refusal) => return Ok(refusal),
    };
    let place = match readable_thread(&state, &auth, ids).await? {
        Ok(place) => place,
        Err(refusal) => return Ok(refusal),
    };
    let key = match provider_key(&state, &auth, &record)? {
        Ok(key) => key,
        Err(problem) => return Ok(not_ready(problem)),
    };
    let user = auth.owner_user_id();
    let start = state
        .store
        .begin_fix(user, &record, unix_timestamp())
        .map_err(|error| {
            tracing::error!(%error, "a fix was not counted, so it was not made");
            OrchestratorError::StorageUnavailable
        })?;
    let row = match start {
        FixStart::Counted(row) => row,
        FixStart::MinuteLimit { retry_after } => {
            return Ok(over_limit(
                "fix_minute_limit",
                "Too many messages to fix. Try again in a moment.".to_string(),
                retry_after,
            ))
        }
        FixStart::DayLimit { retry_after } => {
            return Ok(over_limit(
                "fix_day_limit",
                format!("You have used your {FIXES_PER_DAY} fixes for today."),
                retry_after,
            ))
        }
    };
    let work = FixWork {
        row,
        record,
        key,
        owner: user.to_string(),
        place,
        text: text.clone(),
        deadline,
    };
    // On its own task: when the caller leaves, the call is still finished and counted (VI-R205).
    let outcome = tokio::spawn(work.run(state)).await.unwrap_or(FAILED);
    let (text, outcome, reason) = match outcome {
        FixOutcome::Fixed(fixed) => (fixed, "fixed", None),
        FixOutcome::Same => (text, "same", None),
        FixOutcome::Kept(reason) => (text, "kept", Some(reason.to_string())),
    };
    answer_whole(
        "vam.v1.VoiceFixed",
        &VoiceFixed {
            text,
            outcome: outcome.to_string(),
            reason,
        },
    )
}

/// One counted fix.
struct FixWork {
    row: i64,
    record: ModelRow,
    key: Option<SecretString>,
    owner: String,
    place: Option<ThreadPlace>,
    text: String,
    deadline: Instant,
}

impl FixWork {
    async fn run(self, state: AppState) -> FixOutcome {
        let nonce = crate::host_tools::new_fence_nonce();
        let thread = match self.thread(&state).await {
            Ok(thread) => thread,
            Err(outcome) => return outcome,
        };
        if Instant::now() >= self.deadline {
            return self.failed("too_slow", None);
        }
        let entry = shared_entry(&state, &self.record);
        let call = ChatCall {
            entry: &entry,
            key: self.key.as_ref(),
            nonce: nonce.as_str(),
            thread: &thread,
        };
        let target = state.store.voice_target();
        let Answer { text, tokens } =
            match timeout_at(self.deadline, voice::fix::fix(&target, &call, &self.text)).await {
                Ok(Ok(answer)) => answer,
                Ok(Err(failure)) => return self.failed("failed", failure.status()),
                Err(_) => return self.failed("too_slow", None),
            };
        // The provider charges for a whole answer, whatever it says (VI-R211).
        if let Err(error) = state.store.finish_fix(self.row, &self.record, tokens) {
            tracing::error!(model_id = %self.record.id, %error, "the count of a fix was not saved");
        }
        let Some(fixed) = text else {
            return self.failed("failed", None);
        };
        if fixed == self.text.trim() {
            return FixOutcome::Same;
        }
        if fixed.contains(nonce.as_str()) {
            return NOT_YOUR_WORDS;
        }
        let (said, answer) = (self.text.clone(), fixed.clone());
        let check =
            tokio::task::spawn_blocking(move || voice_fix::still_your_words(&said, &answer));
        match timeout_at(self.deadline, check).await {
            Ok(Ok(true)) => FixOutcome::Fixed(fixed),
            Ok(Ok(false)) => NOT_YOUR_WORDS,
            Ok(Err(_)) => self.failed("failed", None),
            Err(_) => self.failed("too_slow", None),
        }
    }

    /// What the model gets from the thread. Without the secrets of the vault nothing may be sent,
    /// because the text or the thread could hold one.
    async fn thread(&self, state: &AppState) -> Result<String, FixOutcome> {
        let (state, owner) = (state.clone(), self.owner.clone());
        let (text, place) = (self.text.clone(), self.place.clone());
        let read = tokio::task::spawn_blocking(move || {
            let secrets = KnownSecrets::of(&state.vault, &owner).map_err(|_| FAILED)?;
            if secrets.stop(&text) {
                return Err(SECRET);
            }
            Ok(place.map_or_else(String::new, |place| {
                voice_fix::thread_material(&state.store, &place, &secrets)
            }))
        });
        match timeout_at(self.deadline, read).await {
            Ok(Ok(thread)) => thread,
            Ok(Err(_)) => Err(self.failed("failed", None)),
            Err(_) => Err(self.failed("too_slow", None)),
        }
    }

    /// Logs a failure, without a word of the message or the provider.
    fn failed(&self, reason: &'static str, status: Option<u16>) -> FixOutcome {
        tracing::warn!(
            model_id = %self.record.id,
            provider = %self.record.provider,
            reason,
            status,
            "a fix failed"
        );
        FixOutcome::Kept(reason)
    }
}

/// The record as the shared model list has it, with what the code knows of its model's reasoning.
fn shared_entry(state: &AppState, record: &ModelRow) -> vam_inference::ModelCatalogEntry {
    state
        .store
        .model_catalog()
        .callable_entry(&record.model_name)
        .filter(|entry| entry.provider == record.provider)
        .unwrap_or_else(|| record.to_entry())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::{NewSecret, SecretKind, SecretScope, ORG_OWNER_USER_ID};
    use vam_spec::secret_auth::SecretAuth;

    /// KT-R302: the secret key of an AWS secret would go to the provider as a bearer token.
    #[test]
    fn voice_never_gets_an_aws_key() {
        let store = crate::workflow::SqliteWorkflowStore::in_memory().unwrap();
        let vault = SecretsVault::for_tests(std::sync::Arc::new(store));
        let aws = SecretAuth::Aws {
            access_key_id: "AKIAIOSFODNN7EXAMPLE".into(),
            region: "eu-west-1".into(),
            service: "s3".into(),
        };
        let record = ModelRow::from_builtin(&vam_inference::ModelCatalogEntry {
            provider: "openai".into(),
            secret_ref: "voice/key".into(),
            ..Default::default()
        });
        let ask = || key_for(&vault, "ada", &record).unwrap();
        assert_eq!(ask().unwrap_err(), missing_key("openai"));
        for auth in [SecretAuth::Bearer, aws] {
            vault
                .put(NewSecret {
                    binding_id: "voice/key",
                    value: "the-value",
                    kind: Some(SecretKind::Egress),
                    auth: Some(&auth),
                    allowed_destinations: &["api.voice.example".to_string()],
                    idempotency_key: None,
                    scope: SecretScope::Org,
                    owner_user_id: ORG_OWNER_USER_ID,
                })
                .unwrap();
            match ask() {
                Ok(key) => assert!(auth.is_plain() && key.is_some()),
                Err(problem) => assert!(!auth.is_plain() && problem.contains("voice/key")),
            }
        }
    }
}
