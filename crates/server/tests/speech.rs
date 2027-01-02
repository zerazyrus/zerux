//! Voice over HTTP and its socket, with a program that plays the speech worker and a server that
//! plays the cloud services. Installed models are made up with what Unix tells of a file.
#![cfg(unix)]

mod common;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest, http::HeaderValue};

const WHOLE: &str = "handy-computer/whisper-tiny-gguf";
const STREAMING: &str = "handy-computer/moonshine-streaming-tiny-gguf";

struct Voice {
    base: String,
    cookie: String,
    http: reqwest::Client,
    models: PathBuf,
}

impl Voice {
    async fn new(server: &zerux_server::Server, dir: &tempfile::TempDir) -> Voice {
        Voice { base: format!("http://127.0.0.1:{}", server.port), cookie: common::sign_in(server).await, http: reqwest::Client::new(), models: dir.path().join("data/speech/models") }
    }

    async fn answer(&self, request: reqwest::RequestBuilder) -> (u16, Value) {
        let response = request.header("cookie", &self.cookie).send().await.unwrap();
        (response.status().as_u16(), serde_json::from_slice(&response.bytes().await.unwrap()).unwrap_or_default())
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        self.answer(self.http.get(format!("{}/api/voice/{path}", self.base))).await
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        self.answer(self.http.post(format!("{}/api/voice/{path}", self.base)).json(&body)).await
    }

    /// Sends `samples` of silence as 16-bit audio.
    async fn transcribe(&self, path: &str, samples: usize) -> (u16, Value) {
        let options = options().to_string();
        let body = [&(options.len() as u32 | 0x8000_0000).to_le_bytes()[..], options.as_bytes(), &vec![0; samples * 2]].concat();
        self.answer(self.http.post(format!("{}/api/voice/{path}", self.base)).body(body)).await
    }

    async fn socket(&self) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
        let mut request = format!("{}/ws/voice", self.base.replace("http", "ws")).into_client_request().unwrap();
        request.headers_mut().insert("cookie", HeaderValue::from_str(&self.cookie).unwrap());
        tokio_tungstenite::connect_async(request).await.unwrap().0
    }

    /// What the worker was asked to, without its audio.
    fn asked(&self) -> Vec<Value> {
        let calls = std::fs::read_to_string(self.models.join("fake-speech")).unwrap_or_default();
        calls.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }

    fn kinds(&self) -> Vec<String> {
        self.asked().iter().map(|request| request["kind"].as_str().unwrap().to_owned()).collect()
    }

    fn plan(&self, what: &str) {
        std::fs::write(self.models.join("fake-speech-plan"), what).unwrap();
    }

    /// Puts an empty file of the right size in place of a model, noted as checked before.
        async fn install(&self, id: &str) {
        use std::os::unix::fs::MetadataExt;
        let catalog: Vec<Value> = serde_json::from_str(include_str!("../src/speech/catalog.json")).unwrap();
        let model = catalog.iter().find(|model| model["id"] == id).unwrap();
        std::fs::create_dir_all(&self.models).unwrap();
        let path = self.models.join(model["filename"].as_str().unwrap());
        std::fs::File::create(&path).unwrap().set_len(model["size"].as_u64().unwrap()).unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        let milliseconds = meta.mtime() * 1000 + meta.mtime_nsec() / 1_000_000;
        let marker = format!("{}:{}:{milliseconds}:{}:{}", model["sha256"].as_str().unwrap(), meta.size(), meta.dev(), meta.ino());
        std::fs::write(format!("{}.verified", path.display()), marker).unwrap();
    }
}

fn options() -> Value {
    json!({ "speechLanguage": "en", "speechTranslateToEnglish": false, "speechCustomWords": [{ "term": "GitHub", "aliases": [] }], "speechRemoveFillerWords": true, "speechSilenceFiltering": false })
}

async fn next(socket: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin)) -> Message {
    tokio::time::timeout(Duration::from_secs(20), socket.next()).await.unwrap().unwrap().unwrap()
}

async fn event(socket: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin)) -> Value {
    serde_json::from_str(next(socket).await.to_text().unwrap()).unwrap()
}

fn text(value: Value) -> Message {
    Message::Text(value.to_string().into())
}

#[tokio::test]
async fn without_a_model_voice_says_what_is_missing() {
    let (server, dir) = common::start().await;
    let voice = Voice::new(&server, &dir).await;
    let (status, refused) = {
        let response = voice.http.get(format!("{}/api/voice/status", voice.base)).send().await.unwrap();
        (response.status().as_u16(), response.json::<Value>().await.unwrap())
    };
    assert_eq!((status, &refused["reason"]), (401, &json!("missing_credential")));
    let (_, status) = voice.get("status").await;
    assert_eq!((&status["state"], &status["modelLoadState"], &status["gpuDevices"][0]["id"]), (&json!("missing-model"), &json!("unloaded"), &json!("fake0")));
    let (_, list) = voice.get("models?benchmarks=1").await;
    let tiny = list["models"].as_array().unwrap().iter().find(|model| model["id"] == "TelegramMessenger/TinyASR/vi").unwrap();
    assert_eq!((&tiny["state"], &tiny["active"], &tiny["recommended"]), (&json!("downloadable"), &json!(false), &json!(true)));
    assert!(tiny["benchmark"]["accuracy"]["vi"]["grade"].is_string());
    assert_eq!(voice.transcribe("transcribe", 4).await.1["reason"], "invalid_command");
    assert_eq!(voice.post("models/select", json!({ "modelId": WHOLE })).await.1["reason"], "invalid_command");
    assert_eq!(voice.post("models/link", json!({ "path": dir.path() })).await.1["reason"], "speech_model_unmatched");
    let (status, failed) = voice.post("models/download", json!({ "modelId": WHOLE })).await;
    assert_eq!((status, &failed["_tag"]), (500, &json!("EnvironmentInternalError")));
    assert!(failed["detail"].as_str().unwrap().starts_with("Could not reach the model download server."), "{failed}");
}

#[tokio::test]
async fn a_recording_is_written_down_by_a_model_that_stays_loaded() {
    let (server, dir) = common::start().await;
    let voice = Voice::new(&server, &dir).await;
    voice.install(WHOLE).await;
    assert_eq!(voice.post("models/select", json!({ "modelId": WHOLE })).await.0, 200);
    assert_eq!(voice.post("models/prepare", json!({})).await, (200, Value::Null));
    assert_eq!(voice.get("status").await.1["modelLoadState"], "loaded");
    // The term of the dictionary is found, and the filler goes.
    assert_eq!(voice.transcribe("transcribe", 4).await, (200, json!({ "text": "GitHub 4" })));
    assert_eq!(voice.transcribe("transcribe", 5).await.1["text"], "GitHub 5");
    assert_eq!(voice.kinds(), ["load", "transcribe", "transcribe"]);
    assert_eq!(voice.asked()[1]["language"], "en-US");
    assert_eq!(voice.transcribe("transcribe", 0).await.1["reason"], "invalid_audio");
    assert_eq!(voice.post("models/unload", json!({})).await.0, 200);
    assert_eq!(voice.get("status").await.1["modelLoadState"], "unloaded");
    // Not to be kept: it goes by itself once the recording is done.
    assert_eq!(voice.post("model-unload-timeout", json!({ "timeout": "immediately" })).await.1["modelUnloadTimeout"], "immediately");
    voice.transcribe("transcribe", 4).await;
    for _ in 0..100 {
        if voice.get("status").await.1["modelLoadState"] == "unloaded" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(voice.get("status").await.1["modelLoadState"], "unloaded");
}

#[tokio::test]
async fn a_recording_given_up_on_frees_the_model() {
    let (server, dir) = common::start().await;
    let voice = Voice::new(&server, &dir).await;
    voice.install(WHOLE).await;
    voice.post("models/select", json!({ "modelId": WHOLE })).await;
    voice.plan("hangs");
    let hanging = tokio::time::timeout(Duration::from_secs(3), voice.transcribe("transcribe", 4));
    let (gave_up, ()) = tokio::join!(hanging, async {
        while !voice.kinds().contains(&"transcribe".to_owned()) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(voice.get("status").await.1["state"], "transcribing");
        assert_eq!(voice.transcribe("transcribe", 4).await.1["reason"], "speech_busy");
        assert_eq!(voice.post("models/prepare", json!({})).await.1["reason"], "speech_busy");
    });
    assert!(gave_up.is_err());
    voice.plan("");
    for _ in 0..100 {
        if voice.get("status").await.1["state"] == "ready" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(voice.transcribe("transcribe", 6).await.1["text"], "GitHub 6");
}

#[tokio::test]
async fn a_graphics_processor_that_fails_gives_way_to_the_cpu() {
    let (server, dir) = common::start().await;
    let voice = Voice::new(&server, &dir).await;
    voice.install(WHOLE).await;
    voice.install(STREAMING).await;
    voice.post("models/select", json!({ "modelId": WHOLE })).await;
    voice.plan("gpu-fails");
    assert_eq!(voice.get("status").await.1["benchmarkTier"], "accelerated");
    assert_eq!(voice.transcribe("transcribe", 4).await.1["text"], "GitHub 4");
    assert_eq!(voice.get("status").await.1["benchmarkTier"], "cpu");
    assert_eq!(voice.asked().iter().filter(|request| request["kind"] == "load").map(|load| load["acceleration"].as_str().unwrap().to_owned()).collect::<Vec<_>>(), ["auto", "cpu"]);
    // In the middle of a recording nothing of it is lost.
    voice.post("models/select", json!({ "modelId": STREAMING })).await;
    let mut socket = voice.socket().await;
    socket.send(text(json!({ "type": "start", "options": options(), "audioEncoding": "pcm16" }))).await.unwrap();
    assert_eq!(event(&mut socket).await["type"], "ready");
    socket.send(Message::Binary(vec![0; 20].into())).await.unwrap();
    assert_eq!(event(&mut socket).await["text"]["tentative"], " 10");
    socket.send(text(json!({ "type": "finish" }))).await.unwrap();
    assert_eq!(event(&mut socket).await, json!({ "type": "finished", "text": "GitHub 10" }));
    // Chosen by the user, it is not replaced.
    voice.post("models/select", json!({ "modelId": WHOLE })).await;
    assert_eq!(voice.post("acceleration", json!({ "acceleration": "gpu:fake0" })).await.1["benchmarkTier"], "accelerated");
    assert_eq!(voice.transcribe("transcribe", 4).await.0, 500);
}

#[tokio::test]
async fn a_recording_is_written_down_while_it_is_spoken() {
    let (server, dir) = common::start().await;
    let voice = Voice::new(&server, &dir).await;
    voice.install(STREAMING).await;
    voice.post("models/select", json!({ "modelId": STREAMING })).await;
    let mut socket = voice.socket().await;
    socket.send(text(json!({ "type": "start", "options": options() }))).await.unwrap();
    assert_eq!(event(&mut socket).await, json!({ "type": "ready" }));
    for (piece, heard) in [(8, " 2"), (4, " 3")] {
        socket.send(Message::Binary(vec![0; piece].into())).await.unwrap();
        let update = event(&mut socket).await;
        assert_eq!((&update["type"], &update["text"]), (&json!("update"), &json!({ "committed": "GitHub", "tentative": heard })));
    }
    assert_eq!(voice.transcribe("transcribe", 4).await.1["reason"], "speech_busy");
    // Given up: the model is ready for the next recording, without being loaded again.
    socket.close(None).await.unwrap();
    for _ in 0..100 {
        if voice.get("status").await.1["state"] == "ready" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut socket = voice.socket().await;
    socket.send(text(json!({ "type": "start", "options": options(), "partialText": false }))).await.unwrap();
    event(&mut socket).await;
    socket.send(Message::Binary(vec![0; 4].into())).await.unwrap();
    assert_eq!(event(&mut socket).await, json!({ "type": "update", "revision": 1, "text": null }));
    socket.send(text(json!({ "type": "finish" }))).await.unwrap();
    assert_eq!(event(&mut socket).await["text"], "GitHub 1");
    assert!(matches!(next(&mut socket).await, Message::Close(Some(frame)) if u16::from(frame.code) == 1000));
    assert_eq!(voice.kinds(), ["load", "begin", "feed", "feed", "reset", "begin", "feed", "finish"]);
}

#[tokio::test]
async fn a_socket_used_wrongly_says_so_and_closes() {
    let (server, dir) = common::start().await;
    let voice = Voice::new(&server, &dir).await;
    voice.install(STREAMING).await;
    voice.post("models/select", json!({ "modelId": STREAMING })).await;
    let start = || text(json!({ "type": "start", "options": options() }));
    let wrong = [
        (vec![text(json!({ "type": "finish" }))], "Start speech transcription before finishing."),
        (vec![Message::Binary(vec![0; 4].into())], "Start speech transcription before sending audio."),
        (vec![Message::Binary(vec![0; 64_001].into())], "Speech audio chunk is too large."),
        (vec![text(json!("x".repeat(300_001)))], "Invalid speech stream command."),
        (vec![start(), start()], "Speech stream already started."),
        (vec![start(), Message::Binary(vec![0; 3].into())], "Live transcription failed. Please try recording again."),
        (vec![text(json!({ "type": "sing" }))], "Live transcription failed. Please try recording again."),
    ];
    for (frames, message) in wrong {
        let mut socket = voice.socket().await;
        for frame in frames {
            socket.send(frame).await.unwrap();
        }
        let mut last = event(&mut socket).await;
        if last["type"] == "ready" {
            last = event(&mut socket).await;
        }
        assert_eq!(last, json!({ "type": "error", "message": message }));
        assert!(matches!(next(&mut socket).await, Message::Close(Some(frame)) if u16::from(frame.code) == 1008));
        for _ in 0..100 {
            if voice.get("status").await.1["state"] == "ready" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    // The page opens it with a ticket.
    let (_, ticket) = voice.answer(voice.http.post(format!("{}/api/auth/websocket-ticket/media", voice.base))).await;
    let address = format!("{}/ws/voice?wsTicket={}", voice.base.replace("http", "ws"), ticket["ticket"].as_str().unwrap());
    let mut socket = tokio_tungstenite::connect_async(address).await.unwrap().0;
    socket.send(start()).await.unwrap();
    assert_eq!(event(&mut socket).await["type"], "ready");
    assert!(tokio_tungstenite::connect_async(format!("{}/ws/voice", voice.base.replace("http", "ws"))).await.is_err());
}

#[tokio::test]
async fn removing_the_selected_model_selects_another() {
    let (server, dir) = common::start().await;
    let voice = Voice::new(&server, &dir).await;
    voice.install(WHOLE).await;
    voice.install(STREAMING).await;
    voice.post("models/select", json!({ "modelId": WHOLE })).await;
    voice.post("models/prepare", json!({})).await;
    assert_eq!(voice.post("models/remove", json!({ "modelId": WHOLE })).await.0, 200);
    let (_, status) = voice.get("status").await;
    assert_eq!((&status["modelId"], &status["state"], &status["modelLoadState"]), (&json!(STREAMING), &json!("ready"), &json!("unloaded")));
}

type Calls = Arc<Mutex<Vec<(String, HeaderMap, String)>>>;

/// Plays every host on the internet: the first part of a path is the host asked.
async fn internet(answers: HashMap<&'static str, (u16, Value)>) -> (String, Calls) {
    let calls = Calls::default();
    let seen = Arc::clone(&calls);
    let answer = async move |uri: Uri, headers: HeaderMap, body: Bytes| -> Response {
        seen.lock().unwrap().push((uri.to_string(), headers, String::from_utf8_lossy(&body).into_owned()));
        if uri.path().starts_with("/huggingface.co/") {
            // Never gets further.
            let first = futures_util::stream::iter([Ok::<_, std::io::Error>(Bytes::from_static(b"part"))]);
            return axum::body::Body::from_stream(first.chain(futures_util::stream::pending())).into_response();
        }
        match answers.get(uri.path()) {
            Some((status, body)) => (StatusCode::from_u16(*status).unwrap(), axum::Json(body.clone())).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().fallback(answer);
    tokio::spawn(async move { axum::serve(listener, app).await });
    (address, calls)
}

#[tokio::test]
async fn one_model_is_fetched_at_a_time_and_can_be_cancelled() {
    let (address, _calls) = internet(HashMap::new()).await;
    let (server, dir) = common::start_with(&address).await;
    let voice = Voice::new(&server, &dir).await;
    let (ended, ()) = tokio::join!(voice.post("models/download", json!({ "modelId": WHOLE })), async {
        let state = async || voice.get("models").await.1["models"].as_array().unwrap().iter().find(|model| model["id"] == WHOLE).unwrap().clone();
        while state().await["downloaded"] != 4 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(state().await["state"], "downloading");
        assert_eq!(voice.post("models/download", json!({ "modelId": STREAMING })).await.1["reason"], "speech_busy");
        voice.post("models/cancel", json!({ "modelId": WHOLE })).await;
        assert_eq!(state().await["state"], "downloadable");
    });
    assert_eq!((ended.0, &ended.1["cancelled"]), (200, &json!(true)));
}

#[tokio::test]
async fn a_cloud_service_gets_the_recording_with_the_users_key() {
    let answers = HashMap::from([
        ("/api.openai.com/v1/audio/transcriptions", (200, json!({ "text": " Um, github works. " }))),
        ("/api.x.ai/v1/stt", (401, json!({ "error": "no" }))),
        ("/openrouter.ai/api/v1/models", (200, json!({ "data": [{ "id": "someone/listens", "name": " Listens " }, { "id": "openrouter/auto" }] }))),
        ("/openrouter.ai/api/v1/audio/transcriptions", (200, json!({ "text": "xin chào" }))),
        ("/openrouter.ai/api/v1/auth/keys", (200, json!({ "key": "sk-or-made" }))),
    ]);
    let (address, calls) = internet(answers).await;
    let (server, dir) = common::start_with(&address).await;
    let voice = Voice::new(&server, &dir).await;
    assert_eq!(voice.transcribe("cloud/openai/transcribe", 4).await, (422, json!({ "_tag": "CloudSpeechError", "provider": "openai", "reason": "missing-key" })));
    for provider in ["openai", "xai"] {
        assert_eq!(voice.post(&format!("cloud/{provider}/key"), json!({ "key": format!("sk-{provider}") })).await.0, 204);
    }
    assert_eq!(voice.get("cloud/keys").await.1, json!({ "openai": true, "xai": true, "openrouter": false, "elevenlabs": false }));
    assert!(!std::fs::read_to_string(dir.path().join("data/settings.json")).unwrap().contains("sk-openai"));
    assert_eq!(voice.transcribe("cloud/openai/transcribe", 4).await, (200, json!({ "text": "GitHub works." })));
    {
        let calls = calls.lock().unwrap();
        let (_, headers, body) = calls.last().unwrap();
        assert_eq!(headers["authorization"], "Bearer sk-openai");
        assert!(body.contains("gpt-transcribe") && body.contains("dictation.wav") && body.contains("RIFF"));
    }
    assert_eq!(voice.transcribe("cloud/xai/transcribe", 4).await.1["reason"], "rejected-key");
    voice.post("cloud/xai/key", json!({ "key": null })).await;
    assert_eq!(voice.transcribe("cloud/xai/transcribe", 4).await.1["reason"], "missing-key");

    // Signing in to OpenRouter makes its key; the browser comes back without a session.
    let back = format!("{}/api/voice/cloud/openrouter/callback", voice.base.replace("127.0.0.1", "localhost"));
    assert_eq!(voice.post("cloud/openrouter/sign-in", json!({ "callbackUrl": "https://elsewhere.test/" })).await.1["reason"], "invalid_command");
    let (_, started) = voice.post("cloud/openrouter/sign-in", json!({ "callbackUrl": back })).await;
    let state = started["state"].as_str().unwrap();
    assert!(started["authorizationUrl"].as_str().unwrap().starts_with("https://openrouter.ai/auth?callback_url="));
    assert_eq!(voice.post("cloud/openrouter/sign-in/status", json!({ "state": state })).await.1["status"], "pending");
    let page = voice.http.get(format!("{back}?state={state}&code=c1")).send().await.unwrap();
    assert_eq!(page.status(), 200);
    assert!(page.text().await.unwrap().contains("Signed in to OpenRouter"));
    assert_eq!(voice.post("cloud/openrouter/sign-in/status", json!({ "state": state })).await.1["status"], "signed-in");
    assert_eq!(voice.http.get(format!("{back}?state={state}&code=c1")).send().await.unwrap().status(), 400);
    assert_eq!(voice.post("cloud/openrouter/sign-in/status", json!({ "state": state })).await.1["status"], "signed-in");
    assert_eq!(voice.post("cloud/openrouter/sign-in/code", json!({ "state": "other", "code": "c" })).await, (422, json!({ "_tag": "OpenRouterSignInError", "reason": "expired" })));

    assert_eq!(voice.get("cloud/openrouter/models").await.1, json!({ "models": [{ "id": "someone/listens", "name": "Listens" }] }));
    assert_eq!(voice.transcribe("cloud/openrouter/transcribe?model=someone/else", 4).await.1["reason"], "model-unavailable");
    assert_eq!(voice.transcribe("cloud/openrouter/transcribe?model=someone/listens", 4).await.1["text"], "xin chào");
    let calls = calls.lock().unwrap();
    let (_, headers, body) = calls.last().unwrap();
    assert_eq!(headers["authorization"], "Bearer sk-or-made");
    let sent: Value = serde_json::from_str(body).unwrap();
    assert_eq!((&sent["provider"], &sent["input_audio"]["format"], &sent["language"]), (&json!({ "zdr": true }), &json!("wav"), &json!("en")));
}
