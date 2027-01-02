//! `/api/voice`: what the app asks about speech over HTTP.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State as Extract};
use axum::http::{HeaderName, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::service::{self, Error, Options};
use super::sound::Encoding;
use super::readings::{self, Known, Reading};
use super::{cleanup, cloud, cloud_voice, local_voice, sign_in};
use crate::{State, auth};

/// About four and a half hours of 32-bit samples. The recording is held in memory.
const LARGEST_RECORDING: usize = 1 << 30;
pub const LARGEST_OPTIONS: usize = 300_000;
const AUDIO_PATH: &str = "/api/voice/synthesis/audio";

type App = Extract<Arc<State>>;
type Answer = Result<Response, Response>;

fn invalid(reason: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "_tag": "EnvironmentRequestInvalidError", "code": "invalid_request", "reason": reason, "traceId": trace() }))).into_response()
}

fn trace() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// `detail` is shown to the user.
fn internal(detail: Option<String>) -> Response {
    let mut body = json!({ "_tag": "EnvironmentInternalError", "code": "internal_error", "reason": "internal_error", "traceId": trace() });
    if let Some(detail) = detail {
        body["detail"] = json!(detail);
    }
    (StatusCode::INTERNAL_SERVER_ERROR, Json(body)).into_response()
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        match self {
            Error::InvalidAudio => invalid("invalid_audio"),
            Error::Unsupported => invalid("speech_unavailable"),
            Error::Busy | Error::Cancelled => invalid("speech_busy"),
            Error::NoModel => invalid("invalid_command"),
            Error::Unmatched => invalid("speech_model_unmatched"),
            Error::Download(failure) => {
                eprintln!("[speech] a download failed: {failure:?}");
                internal(failure.text())
            }
            Error::Failed(error) => {
                eprintln!("[speech] {error}");
                internal(None)
            }
        }
    }
}

fn cloud_refusal(provider: &str, error: cloud::Error) -> Response {
    match error {
        cloud::Error::InvalidAudio => invalid("invalid_audio"),
        cloud::Error::Refused(reason) => (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "_tag": "CloudSpeechError", "provider": provider, "reason": reason }))).into_response(),
    }
}

async fn signed_in(Extract(state): App, request: Request, next: Next) -> Response {
    match state.auth.session(request.headers()) {
        Some(_) => next.run(request).await,
        None => auth::no_session(request.headers()),
    }
}

pub fn router(state: &Arc<State>) -> Router<Arc<State>> {
    Router::new()
        .route("/api/voice/transcribe", post(transcribe))
        .route("/api/voice/cloud/{provider}/transcribe", post(transcribe_in_cloud))
        .layer(DefaultBodyLimit::max(LARGEST_RECORDING))
        .route("/api/voice/status", get(async |state: App| Json(service::status(&state).await)))
        .route("/api/voice/models", get(models))
        .route("/api/voice/models/prepare", post(async |state: App| service::prepare(&state).await))
        .route("/api/voice/models/unload", post(async |state: App| service::unload(&state).await))
        .route("/api/voice/models/download", post(download))
        .route("/api/voice/models/select", post(select))
        .route("/api/voice/models/cancel", post(cancel))
        .route("/api/voice/models/remove", post(remove))
        .route("/api/voice/models/link", post(link))
        .route("/api/voice/acceleration", post(acceleration))
        .route("/api/voice/model-unload-timeout", post(unload_timeout))
        .route("/api/voice/post-process", post(clean_up))
        .route("/api/voice/cloud/keys", get(keys))
        .route("/api/voice/cloud/{provider}/key", post(set_key))
        .route("/api/voice/cloud/openrouter/models", get(cloud_models))
        .route("/api/voice/cloud/openrouter/sign-in", post(start_sign_in))
        .route("/api/voice/cloud/openrouter/sign-in/code", post(finish_sign_in))
        .route("/api/voice/cloud/openrouter/sign-in/status", post(sign_in_status))
        .route("/api/voice/synthesis/{provider}/models", get(voices))
        .route("/api/voice/synthesis/{provider}/stream", post(read_aloud))
        .route("/api/voice/synthesis/timings", post(async |Extract(state): App, Json(known): Json<Known>| Json(readings::timings(&state, known).await)))
        .route("/api/voice/synthesis/math", post(formulas))
        .route("/api/voice/synthesis/local/prepare", post(prepare_voice))
        .route("/api/voice/synthesis/local/models/download", post(download_voice))
        .route("/api/voice/synthesis/local/models/cancel", post(cancel_voice))
        .route("/api/voice/synthesis/local/models/remove", post(remove_voice))
        .route("/api/voice/synthesis/local/models/link", post(link_voices))
        .route(AUDIO_PATH, post(stop_reading))
        .route_layer(middleware::from_fn_with_state(Arc::clone(state), signed_in))
        // Players send no session; the token is the proof.
        .route(AUDIO_PATH, get(audio))
        // OpenRouter sends the browser here without a session; the state it carries is the proof.
        .route(sign_in::CALLBACK_PATH, get(callback))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OfModel {
    model_id: String,
}

fn list(state: &State) -> Response {
    Json(service::models(state, false)).into_response()
}

async fn models(Extract(state): App, Query(query): Query<HashMap<String, String>>) -> Json<Value> {
    Json(service::models(&state, query.get("benchmarks").is_some_and(|wanted| wanted == "1")))
}

async fn download(Extract(state): App, Json(input): Json<OfModel>) -> Answer {
    let cancelled = service::download(&state, &input.model_id).await.map_err(Error::into_response)?;
    let mut models = service::models(&state, false);
    models["cancelled"] = json!(cancelled);
    Ok(Json(models).into_response())
}

async fn select(Extract(state): App, Json(input): Json<OfModel>) -> Answer {
    service::select(&state, &input.model_id).await.map_err(Error::into_response)?;
    Ok(list(&state))
}

async fn cancel(Extract(state): App, Json(input): Json<OfModel>) -> Response {
    service::cancel_download(&state, &input.model_id).await;
    list(&state)
}

async fn remove(Extract(state): App, Json(input): Json<OfModel>) -> Answer {
    service::remove(&state, &input.model_id).await.map_err(Error::into_response)?;
    Ok(list(&state))
}

#[derive(Deserialize)]
struct OfPath {
    path: String,
}

async fn link(Extract(state): App, Json(input): Json<OfPath>) -> Answer {
    service::link(&state, input.path).await.map_err(Error::into_response)?;
    Ok(list(&state))
}

#[derive(Deserialize)]
struct Acceleration {
    acceleration: String,
}

async fn acceleration(Extract(state): App, Json(input): Json<Acceleration>) -> Answer {
    service::set_acceleration(&state, &input.acceleration).map_err(Error::into_response)?;
    Ok(Json(service::status(&state).await).into_response())
}

#[derive(Deserialize)]
struct UnloadTimeout {
    timeout: String,
}

async fn unload_timeout(Extract(state): App, Json(input): Json<UnloadTimeout>) -> Answer {
    service::set_unload_timeout(&state, &input.timeout).map_err(Error::into_response)?;
    Ok(Json(service::status(&state).await).into_response())
}

/// A recording with its options: a length whose top bits tell how the audio is encoded, the options
/// in JSON, and the audio.
fn unpack(body: &[u8]) -> Option<(Options, Encoding, &[u8])> {
    let (header, rest) = body.split_first_chunk::<4>()?;
    let header = u32::from_le_bytes(*header);
    let (encoding, length) = match header {
        0x8000_0000.. => (Encoding::Pcm16, header - 0x8000_0000),
        0x4000_0000.. => (Encoding::M4a, header - 0x4000_0000),
        _ => (Encoding::Float32, header),
    };
    let length = length as usize;
    if length > LARGEST_OPTIONS || length >= rest.len() {
        return None;
    }
    let (options, audio) = rest.split_at(length);
    Some((Options::parse(options)?, encoding, audio))
}

async fn transcribe(Extract(state): App, body: Result<Bytes, BytesRejection>) -> Answer {
    let body = body.map_err(|_| invalid("invalid_audio"))?;
    let (options, encoding, audio) = unpack(&body).ok_or_else(|| invalid("invalid_audio"))?;
    let text = service::transcribe(&state, audio, encoding, options).await.map_err(Error::into_response)?;
    Ok(Json(json!({ "text": text })).into_response())
}

fn known_provider(provider: &str) -> Result<(), Response> {
    if cloud::PROVIDERS.contains(&provider) { Ok(()) } else { Err(StatusCode::NOT_FOUND.into_response()) }
}

async fn transcribe_in_cloud(Extract(state): App, Path(provider): Path<String>, Query(query): Query<HashMap<String, String>>, body: Result<Bytes, BytesRejection>) -> Answer {
    known_provider(&provider)?;
    let body = body.map_err(|_| invalid("invalid_audio"))?;
    let (options, encoding, audio) = unpack(&body).ok_or_else(|| invalid("invalid_audio"))?;
    let text = cloud::transcribe(&state, &provider, query.get("model").map(String::as_str), audio, encoding, &options).await;
    Ok(Json(json!({ "text": text.map_err(|error| cloud_refusal(&provider, error))? })).into_response())
}

async fn clean_up(Extract(state): App, Json(input): Json<cleanup::Input>) -> Answer {
    let text = cleanup::run(&state, input).await.map_err(|error| internal(Some(error)))?;
    Ok(Json(json!({ "text": text })).into_response())
}

async fn keys(Extract(state): App, Query(query): Query<HashMap<String, String>>) -> Json<Value> {
    let keys = cloud::configured(&state);
    // Read while the user still speaks, so that the end of the recording does not wait for it.
    if query.get("warm").is_some_and(|provider| provider == "openrouter") && keys["openrouter"] == true {
        tokio::spawn(async move { cloud::models(&state).await.map(drop) });
    }
    Json(keys)
}

#[derive(Deserialize)]
struct Key {
    key: Value,
}

async fn set_key(Extract(state): App, Path(provider): Path<String>, Json(input): Json<Key>) -> Answer {
    known_provider(&provider)?;
    cloud::set_key(&state, &provider, input.key).map_err(|error| {
        eprintln!("[speech] the key could not be saved: {error}");
        internal(None)
    })?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn cloud_models(Extract(state): App) -> Answer {
    let models = cloud::models(&state).await.map_err(|error| cloud_refusal("openrouter", error))?;
    Ok(Json(json!({ "models": models.iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>() })).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartSignIn {
    callback_url: Option<String>,
}

async fn start_sign_in(Extract(state): App, Json(input): Json<StartSignIn>) -> Answer {
    let callback = input.callback_url.as_deref();
    if callback.is_some_and(|callback| !sign_in::is_callback(callback)) {
        return Err(invalid("invalid_command"));
    }
    Ok(Json(state.sign_ins.start(callback, &format!("Zerux ({})", state.environment.label))).into_response())
}

#[derive(Deserialize)]
struct Code {
    state: String,
    code: String,
}

async fn finish_sign_in(Extract(state): App, Json(input): Json<Code>) -> Answer {
    sign_in::finish(&state, &input.state, input.code.trim())
        .await
        .map_err(|reason| (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "_tag": "OpenRouterSignInError", "reason": reason }))).into_response())?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
struct OfSignIn {
    state: String,
}

async fn sign_in_status(Extract(state): App, Json(input): Json<OfSignIn>) -> Json<Value> {
    Json(json!({ "status": state.sign_ins.status(&input.state) }))
}

/// Every voice there is but the ones of the browser.
fn speaker(provider: &str) -> Result<&'static str, Response> {
    let mut all = cloud_voice::PROVIDERS.into_iter().chain(["local"]);
    all.find(|known| *known == provider).ok_or_else(|| StatusCode::NOT_FOUND.into_response())
}

async fn voices_of(state: &State, provider: &str) -> Response {
    let mut catalog = if provider == "local" { local_voice::catalog(state) } else { cloud_voice::catalog(state, provider).await };
    if let Some(model) = local_voice::word_timing(state).filter(|_| !cloud_voice::tells_words(provider)) {
        catalog["wordTimingModel"] = model;
    }
    Json(catalog).into_response()
}

async fn voices(Extract(state): App, Path(provider): Path<String>) -> Answer {
    Ok(voices_of(&state, speaker(&provider)?).await)
}

async fn read_aloud(Extract(state): App, Path(provider): Path<String>, Json(reading): Json<Reading>) -> Answer {
    let provider = speaker(&provider)?;
    if !reading.fits() {
        return Err(invalid("invalid_command"));
    }
    let refused = |reason| (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "_tag": "SpeechSynthesisError", "provider": provider, "reason": reason }))).into_response();
    let token = readings::start(&state, provider, reading).await.map_err(refused)?;
    Ok(Json(json!({ "token": token })).into_response())
}

async fn audio(Extract(state): App, Query(query): Query<HashMap<String, String>>) -> Response {
    let at = query.get("at").and_then(|at| at.parse().ok()).filter(|at: &f64| at.is_finite() && *at >= 0.0);
    match query.get("token").and_then(|token| readings::read(&state, token, at)) {
        // Or compression and proxies would wait for more of it.
        Some(audio) => ([(header::CONTENT_TYPE, "audio/mpeg"), (header::CACHE_CONTROL, "no-store, no-transform")], audio).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn stop_reading(Extract(state): App, Query(query): Query<HashMap<String, String>>) -> StatusCode {
    if let Some(token) = query.get("token") {
        state.readings.stop(token);
    }
    StatusCode::NO_CONTENT
}

#[derive(Deserialize)]
struct Formulas {
    formulas: Vec<serde::de::IgnoredAny>,
}

/// The app puts formulas into words itself, and reads them as they are written where it cannot.
async fn formulas(Json(input): Json<Formulas>) -> Json<Value> {
    Json(json!({ "words": vec![Value::Null; input.formulas.len()] }))
}

#[derive(Deserialize)]
struct Prepare {
    model: String,
}

async fn prepare_voice(Extract(state): App, Json(input): Json<Prepare>) -> StatusCode {
    local_voice::prepare(&state, &input.model).await;
    StatusCode::NO_CONTENT
}

async fn download_voice(Extract(state): App, Json(input): Json<OfModel>) -> Answer {
    local_voice::download(&state, &input.model_id).await.map_err(Error::into_response)?;
    Ok(voices_of(&state, "local").await)
}

async fn cancel_voice(Extract(state): App, Json(input): Json<OfModel>) -> Response {
    local_voice::cancel(&state, &input.model_id).await;
    voices_of(&state, "local").await
}

async fn remove_voice(Extract(state): App, Json(input): Json<OfModel>) -> Answer {
    local_voice::remove(&state, &input.model_id).await.map_err(Error::into_response)?;
    Ok(voices_of(&state, "local").await)
}

async fn link_voices(Extract(state): App, Json(input): Json<OfPath>) -> Answer {
    local_voice::link(&state, input.path).await.map_err(Error::into_response)?;
    Ok(voices_of(&state, "local").await)
}

async fn callback(Extract(state): App, Query(query): Query<HashMap<String, String>>) -> Response {
    let given = |name: &str| query.get(name).filter(|value| !value.is_empty());
    let outcome = match (given("state"), given("code")) {
        (Some(sign_in), Some(code)) => sign_in::finish(&state, sign_in, code).await.map_err(sign_in::message),
        _ => Err("OpenRouter didn’t send a sign-in. Return to Zerux and sign in again."),
    };
    let (status, title, detail) = match outcome {
        Ok(()) => (StatusCode::OK, "Signed in to OpenRouter", "Return to Zerux. You can close this tab."),
        Err(detail) => (StatusCode::BAD_REQUEST, "OpenRouter sign-in didn’t finish", detail),
    };
    let headers: [(HeaderName, &str); 4] = [
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'"),
    ];
    (status, headers, Html(include_str!("signed_in.html").replace("__title__", title).replace("__detail__", detail))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_is_read_with_its_options() {
        let options = json!({ "speechLanguage": "vi", "speechTranslateToEnglish": false, "speechCustomWords": [], "speechRemoveFillerWords": true }).to_string();
        let packed = |flag: u32, options: &str, audio: &[u8]| [&(options.len() as u32 | flag).to_le_bytes()[..], options.as_bytes(), audio].concat();
        let read = |body: &[u8]| unpack(body).map(|(options, encoding, audio)| (options.speech_language, options.speech_silence_filtering, encoding, audio.len()));
        assert_eq!(read(&packed(0, &options, &[0; 4])), Some(("vi".into(), true, Encoding::Float32, 4)));
        assert_eq!(read(&packed(0x8000_0000, &options, &[0; 2])).unwrap().2, Encoding::Pcm16);
        assert_eq!(read(&packed(0x4000_0000, &options, &[0; 2])).unwrap().2, Encoding::M4a);
        assert_eq!(read(&packed(0, &options, &[])), None);
        assert_eq!(read(&packed(0, &options.replace("vi", "v"), &[0; 4])), None);
        assert_eq!(read(&[1, 2]), None);
    }
}
