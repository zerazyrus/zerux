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
        let catalog: Vec<Value> = serde_json::from_str(include_str!("../src/speech/catalog.json")).unwrap();
        let model = catalog.iter().find(|model| model["id"] == id).unwrap();
        self.put(model["filename"].as_str().unwrap(), model["size"].as_u64().unwrap(), model["sha256"].as_str().unwrap());
    }

    fn put(&self, name: &str, size: u64, sha256: &str) {
        use std::os::unix::fs::MetadataExt;
        std::fs::create_dir_all(&self.models).unwrap();
        let path = self.models.join(name);
        std::fs::File::create(&path).unwrap().set_len(size).unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        let milliseconds = meta.mtime() * 1000 + meta.mtime_nsec() / 1_000_000;
        let marker = format!("{sha256}:{}:{milliseconds}:{}:{}", meta.size(), meta.dev(), meta.ino());
        std::fs::write(format!("{}.verified", path.display()), marker).unwrap();
    }

    /// The same for a model that speaks, with what such models run on.
    fn install_voice(&self, id: &str) {
        let list: Vec<Value> = serde_json::from_str(include_str!("../src/speech/voices.json")).unwrap();
        let model = list.iter().find(|model| model["id"] == id).unwrap();
        let file = &model["file"];
        self.put(file["path"].as_str().unwrap().rsplit('/').next().unwrap(), file["size"].as_u64().unwrap(), file["sha256"].as_str().unwrap());
        if model["clips"] == true {
            pinned(r#"(?s)clip\("[^"]*", "[^"]*", "vctk/([^"]*)", ([\d_]+), "([^"]*)"\)"#).iter().for_each(|[name, size, sha256]| self.put(name, size.replace('_', "").parse().unwrap(), sha256));
        }
        let build = if cfg!(target_os = "macos") { "macos" } else { "ubuntu" }.to_owned() + if cfg!(target_arch = "aarch64") { "-arm64" } else { "-x64" };
        let [_, sha256, library] = &pinned(&format!(r#"runtime!\("({build}[^"]*)", [\d_]+, "([^"]*)", "([^"]*)"\)"#))[0];
        let library = self.runtime().join(library);
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        std::fs::write(library, "").unwrap();
        std::fs::write(self.runtime().join(".complete"), sha256).unwrap();
    }

    fn runtime(&self) -> PathBuf {
        self.models.parent().unwrap().join("audio-cpp")
    }

    fn install_aligner(&self) {
        let [name, size, sha256] = &pinned(r#"(?s)const ALIGNER.*?path: "([^"]*)",\s*size: ([\d_]+),\s*sha256: "([^"]*)""#)[0];
        self.put(name, size.replace('_', "").parse().unwrap(), sha256);
    }

    async fn voice_model(&self, id: &str) -> Value {
        let (_, catalog) = self.get("synthesis/local/models").await;
        catalog["models"].as_array().unwrap().iter().find(|model| model["id"] == id).unwrap().clone()
    }

    /// Starts to read a text aloud, with what `changes` of the request.
    async fn read(&self, provider: &str, text: &str, changes: Value) -> (u16, Value) {
        let mut request = json!({ "text": text, "model": "supertonic-3", "voice": "", "speed": 1, "language": "vi-VN" });
        request.as_object_mut().unwrap().extend(changes.as_object().unwrap().clone());
        self.post(&format!("synthesis/{provider}/stream"), request).await
    }

    /// Plays without a session, as a player does.
    async fn play(&self, token: &Value, more: &str) -> reqwest::Response {
        self.http.get(format!("{}/api/voice/synthesis/audio?token={}{more}", self.base, token.as_str().unwrap())).send().await.unwrap()
    }

    /// The timings once all of them are there.
    async fn timings(&self, token: &Value) -> Value {
        let (mut words, mut levels) = (Vec::new(), Vec::new());
        loop {
            let (status, mut news) = self.post("synthesis/timings", json!({ "token": token, "after": words.len(), "levelsAfter": levels.len() })).await;
            assert_eq!(status, 200);
            words.append(news["words"].as_array_mut().unwrap());
            levels.append(news["levels"].as_array_mut().unwrap());
            if news["done"] == true {
                return json!({ "words": words, "levels": levels, "seconds": news["durationSeconds"] });
            }
        }
    }
}

/// What the server's list of files says, by a pattern with three groups.
fn pinned(pattern: &str) -> Vec<[String; 3]> {
    let found = regex::Regex::new(pattern).unwrap();
    found.captures_iter(include_str!("../src/speech/voices.rs")).map(|found| [1, 2, 3].map(|group| found[group].to_owned())).collect()
}

/// Seconds of an MP3 whose frames are all alike.
fn seconds(mp3: &[u8]) -> f64 {
    assert_eq!(mp3[..2], [0xff, 0xf3], "{:x?}", &mp3[..4]);
    // 48 kbps
    mp3.len() as f64 / 6_000.0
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

#[tokio::test]
async fn a_reply_is_read_aloud_with_the_time_of_its_words() {
    let (server, dir) = common::start().await;
    let voice = Voice::new(&server, &dir).await;
    assert_eq!(voice.read("local", "Xong.", json!({})).await, (422, json!({ "_tag": "SpeechSynthesisError", "provider": "local", "reason": "missing-model" })));
    assert_eq!(voice.voice_model("supertonic-3").await["install"]["state"], "downloadable");
    voice.install_voice("supertonic-3");
    voice.install_aligner();
    let (_, catalog) = voice.get("synthesis/local/models").await;
    assert_eq!((&catalog["wordTimingModel"]["state"], &catalog["error"]), (&json!("installed"), &Value::Null));
    assert_eq!(voice.voice_model("supertonic-3").await["install"]["state"], "installed");
    assert_eq!(voice.post("synthesis/local/prepare", json!({ "model": "supertonic-3" })).await.0, 204);

    let (status, started) = voice.read("local", "Đã sửa 😀 xong. Anh thử nhé!\n\nCảm ơn.", json!({ "voice": "M1", "speed": 1.25 })).await;
    assert_eq!(status, 200, "{started}");
    let token = &started["token"];
    let response = voice.play(token, "").await;
    assert_eq!((&response.headers()["content-type"], &response.headers()["cache-control"]), (&HeaderValue::from_static("audio/mpeg"), &HeaderValue::from_static("no-store, no-transform")));
    let whole = response.bytes().await.unwrap();
    let timings = voice.timings(token).await;
    let lasts = timings["seconds"].as_f64().unwrap();
    assert!((1.5..1.75).contains(&lasts) && (seconds(&whole) - lasts).abs() < 0.05, "{lasts} {}", seconds(&whole));
    let words: Vec<_> = timings["words"].as_array().unwrap().iter().map(|word| (word["start"].as_u64().unwrap(), word["end"].as_u64().unwrap(), word["startSeconds"].as_f64().unwrap())).collect();
    assert_eq!(words.iter().map(|word| (word.0, word.1)).collect::<Vec<_>>(), [(0, 2), (3, 6), (7, 9), (10, 15), (16, 19), (20, 23), (24, 28), (30, 33), (34, 37)]);
    // The second sentence is in the second half second, after the encoder's silence.
    assert!((words[4].2 - 0.544).abs() < 0.002 && (words[8].2 - 1.144).abs() < 0.002, "{words:?}");
    assert_eq!(timings["levels"].as_array().unwrap().len(), 30);
    assert_eq!(timings["levels"][0]["level"], 1.0);

    // From within it, for players that cannot seek.
    let rest = voice.play(token, "&at=1").await.bytes().await.unwrap();
    assert!(whole.ends_with(&rest) && (seconds(&whole) - seconds(&rest) - 0.98).abs() < 0.04);
    assert_eq!(voice.play(token, "&at=9").await.status(), 404);

    let asked = voice.asked();
    assert_eq!(voice.kinds(), ["loadspeaker", "speak", "loadaligner", "align", "align", "align"].map(str::to_owned));
    assert_eq!(asked[1]["lines"], json!(["Đa\u{303} su\u{31b}\u{309}a xong.", "Anh thu\u{31b}\u{309} nhe\u{301}!", "Ca\u{309}m o\u{31b}n."]));
    assert_eq!((&asked[1]["language"], &asked[1]["options"]), (&json!("vi"), &json!({ "speed": "1.25", "voice_id": "M1" })));
    assert_eq!((&asked[3]["text"], &asked[3]["samples"]), (&json!("da sua xong"), &json!(12_000)));

    assert_eq!(voice.http.post(format!("{}/api/voice/synthesis/audio?token=x", voice.base)).send().await.unwrap().status(), 401);
    assert_eq!(voice.post(&format!("synthesis/audio?token={}", token.as_str().unwrap()), json!({})).await.0, 204);
    assert_eq!(voice.play(token, "").await.status(), 404);
    assert_eq!(voice.post("synthesis/timings", json!({ "token": token, "after": 0 })).await, (200, json!({ "words": [], "done": true })));
    for wrong in [json!({ "text": "" }), json!({ "speed": 2 }), json!({ "language": "v" }), json!({ "text": "x".repeat(32_001) })] {
        assert_eq!(voice.read("local", "Xong.", wrong).await.1["reason"], "invalid_command");
    }
    assert_eq!(voice.post("synthesis/math", json!({ "formulas": [{ "tex": "x", "display": false }], "language": "vi" })).await.1, json!({ "words": [null] }));
}

#[tokio::test]
async fn reading_can_start_at_a_word() {
    let (server, dir) = common::start().await;
    let voice = Voice::new(&server, &dir).await;
    voice.install_voice("supertonic-3");
    let text = "Một hai ba. Bốn năm sáu.";
    // Without the model that finds words it starts with the sentence.
    let (_, started) = voice.read("local", text, json!({ "from": 16 })).await;
    let all = voice.play(&started["token"], "").await.bytes().await.unwrap();
    voice.install_aligner();
    let (_, started) = voice.read("local", text, json!({ "from": 16 })).await;
    let token = &started["token"];
    let cut = voice.play(token, "").await.bytes().await.unwrap();
    // "năm" is at 0.5 + 0.1 and the encoder's silence.
    assert!((seconds(&all) - seconds(&cut) - 0.624).abs() < 0.03, "{} {}", seconds(&all), seconds(&cut));
    let timings = voice.timings(token).await;
    let first = &timings["words"][0];
    assert_eq!((timings["words"].as_array().unwrap().len(), &first["start"], &first["end"]), (2, &json!(16), &json!(19)));
    assert!((0.0..0.03).contains(&first["startSeconds"].as_f64().unwrap()) && timings["levels"][0]["seconds"].as_f64().unwrap() < 0.05, "{timings}");
    // Past the end it is as if nothing was said about it.
    let (_, started) = voice.read("local", text, json!({ "from": 99 })).await;
    assert_eq!(voice.timings(&started["token"]).await["words"].as_array().unwrap().len(), 6);
}

#[tokio::test]
async fn a_voice_that_fails_is_told_apart_from_one_that_ends() {
    let (server, dir) = common::start().await;
    let voice = Voice::new(&server, &dir).await;
    voice.install_voice("supertonic-3");
    voice.plan("mute");
    assert_eq!(voice.read("local", "Một. Hai.", json!({})).await.1["reason"], "unavailable");
    assert_eq!(voice.read("local", "Một. Hai.", json!({ "from": 5 })).await.1["reason"], "unavailable");
    assert_eq!(voice.read("local", "Một.", json!({ "model": "other" })).await.1["reason"], "model-unavailable");
    voice.plan("chokes");
    let (status, started) = voice.read("local", "Một. Hai.", json!({})).await;
    if status == 200 {
        // Either the connection breaks, or there is nothing to open any more.
        let response = voice.play(&started["token"], "").await;
        assert!(response.status() == 404 || response.bytes().await.is_err());
        assert_eq!(voice.play(&started["token"], "").await.status(), 404);
        assert_eq!(voice.timings(&started["token"]).await["seconds"], Value::Null);
    }
    voice.plan("");
    assert_eq!(voice.read("local", "Một. Hai.", json!({})).await.0, 200, "the same process speaks again");
    assert_eq!(voice.kinds().iter().filter(|kind| *kind == "loadspeaker").count(), 1);
}

#[tokio::test]
async fn a_reading_nobody_hears_gives_the_model_back() {
    let (server, dir) = common::start().await;
    let voice = Voice::new(&server, &dir).await;
    voice.install_voice("supertonic-3");
    voice.plan("slowly");
    let long = "Một. ".repeat(200);
    let spoken_at_last = async |token: Value, within: u64| {
        // Waits its turn behind the one before, which takes 40 seconds to its end.
        let (status, next) = tokio::time::timeout(Duration::from_secs(within), voice.read("local", "Hai.", json!({}))).await.unwrap();
        assert_eq!((status, voice.play(&token, "").await.status().as_u16()), (200, 404));
        next["token"].clone()
    };
    let (_, started) = voice.read("local", &long, json!({})).await;
    voice.post(&format!("synthesis/audio?token={}", started["token"].as_str().unwrap()), json!({})).await;
    spoken_at_last(started["token"].clone(), 5).await;
    // A player that goes away may come back, but not forever.
    let (_, started) = voice.read("local", &long, json!({})).await;
    let mut player = voice.play(&started["token"], "").await;
    player.chunk().await.unwrap().unwrap();
    drop(player);
    assert_eq!(voice.play(&started["token"], "").await.status(), 200);
    spoken_at_last(started["token"].clone(), 15).await;
    // One asked for and not waited for never plays.
    assert!(tokio::time::timeout(Duration::from_millis(100), voice.read("local", &long, json!({}))).await.is_err());
    assert_eq!(tokio::time::timeout(Duration::from_secs(5), voice.read("local", "Ba.", json!({}))).await.unwrap().0, 200);
    assert_eq!(voice.kinds().iter().filter(|kind| *kind == "loadspeaker").count(), 1, "stopped without ending the process");
}

#[tokio::test]
async fn models_that_share_files_leave_them_to_each_other() {
    let (server, dir) = common::start().await;
    let voice = Voice::new(&server, &dir).await;
    voice.install_voice("moss-tts-nano");
    voice.install_voice("chatterbox");
    let clip = voice.models.join("p225_023_enhanced.wav");
    let (_, started) = voice.read("local", "Hi.", json!({ "model": "moss-tts-nano", "voice": "male-1" })).await;
    assert!(started["token"].is_string(), "{started}");
    assert!(voice.asked()[1]["clip"].as_str().unwrap().ends_with("p226_023_enhanced.wav"));
    for (model, left) in [("moss-tts-nano", true), ("chatterbox", false)] {
        assert_eq!(voice.post("synthesis/local/models/remove", json!({ "modelId": model })).await.0, 200);
        assert_eq!((clip.exists(), voice.runtime().exists()), (left, left));
        assert_eq!(voice.voice_model(model).await["install"]["state"], "downloadable");
    }
    assert_eq!(voice.post("synthesis/local/models/remove", json!({ "modelId": "other" })).await.1["reason"], "invalid_command");
    assert_eq!(voice.post("synthesis/local/models/link", json!({ "path": dir.path() })).await.1["reason"], "invalid_command");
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
async fn a_model_that_speaks_is_fetched_with_what_it_runs_on() {
    let (address, calls) = internet(HashMap::new()).await;
    let (server, dir) = common::start_with(&address).await;
    let voice = Voice::new(&server, &dir).await;
    voice.install_voice("supertonic-3");
    std::fs::write(voice.runtime().join(".complete"), "an older build").unwrap();
    let state = async |id: &str| voice.voice_model(id).await["install"].clone();
    assert_eq!(state("supertonic-3").await["state"], "installed");
    // It is not on this internet.
    assert_eq!(voice.read("local", "Hi.", json!({})).await.1["reason"], "unavailable");
    assert!(calls.lock().unwrap().iter().any(|(url, ..)| url.starts_with("/github.com/")));
    assert_eq!(voice.post("synthesis/local/models/download", json!({ "modelId": "chatterbox" })).await.0, 500);
    voice.install_voice("supertonic-3");
    let (ended, ()) = tokio::join!(voice.post("synthesis/local/models/download", json!({ "modelId": "chatterbox" })), async {
        while state("chatterbox").await["downloaded"] != 4 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(state("chatterbox").await["state"], "downloading");
        assert_eq!(voice.post("synthesis/local/models/download", json!({ "modelId": "kokoro-82m" })).await.1["reason"], "speech_busy");
        assert_eq!(voice.post("synthesis/local/models/remove", json!({ "modelId": "supertonic-3" })).await.1["reason"], "speech_busy");
        assert_eq!(voice.read("local", "Hi.", json!({})).await.0, 200, "another model still reads");
        assert_eq!(voice.post("synthesis/local/models/cancel", json!({ "modelId": "chatterbox" })).await.0, 200);
        assert_eq!(state("chatterbox").await["state"], "downloadable");
    });
    assert_eq!(ended.0, 200);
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

/// A service that answers with `body` as it is.
async fn service(answers: Vec<(&'static str, u16, &'static str, Vec<u8>)>) -> (String, Calls) {
    let calls = Calls::default();
    let seen = Arc::clone(&calls);
    let answer = async move |uri: Uri, headers: HeaderMap, body: Bytes| -> Response {
        seen.lock().unwrap().push((uri.to_string(), headers, String::from_utf8_lossy(&body).into_owned()));
        match answers.iter().find(|(path, ..)| *path == uri.path()) {
            Some((_, status, kind, body)) => (StatusCode::from_u16(*status).unwrap(), [("content-type", *kind)], body.clone()).into_response(),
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
async fn cloud_services_read_aloud_with_the_users_key() {
    use base64::Engine;
    // Half a second of sound, which has an odd byte too many.
    let samples = [0x10u8, 0x20].repeat(12_000).into_iter().chain([1]).collect::<Vec<_>>();
    let stereo = [0x10u8, 0x20].repeat(44_100);
    // One frame of MPEG 1 at 64 kbps and 44.1 kHz.
    let frame: Vec<u8> = [0xff, 0xfb, 0x50, 0xc0].into_iter().chain([0; 204]).collect();
    let line = |text: &str, from: usize| {
        let times = |plus: f64| text.chars().enumerate().map(|(at, _)| (from + at) as f64 / 1_000.0 + plus).collect::<Vec<_>>();
        let alignment = json!({ "characters": text.chars().map(String::from).collect::<Vec<_>>(), "character_start_times_seconds": times(0.0), "character_end_times_seconds": times(0.001) });
        json!({ "audio_base64": base64::engine::general_purpose::STANDARD.encode(&frame), "alignment": alignment }).to_string()
    };
    let lines = format!("{}\n\n{}\n{}", line("Hi yo", 0), json!({ "audio_base64": "", "alignment": null }), line("u.", 5));
    let list = |value: Value| value.to_string().into_bytes();
    let (address, calls) = service(vec![
        ("/api.x.ai/v1/tts", 200, "audio/pcm", samples),
        ("/api.x.ai/v1/tts/voices", 400, "application/json", b"{}".to_vec()),
        ("/openrouter.ai/api/v1/models", 200, "application/json", list(json!({ "data": [{ "id": "a/one", "supported_voices": ["v1", "v2"] }, { "id": "qwen/qwen-audio-3.0-tts-flash", "name": "Qwen" }] }))),
        ("/openrouter.ai/api/v1/audio/speech", 200, "audio/L16;rate=44100;channels=2", stereo),
        ("/api.elevenlabs.io/v1/models", 200, "application/json", list(json!([{ "model_id": "m1", "name": "One" }, { "model_id": "m2", "can_do_text_to_speech": false }]))),
        ("/api.elevenlabs.io/v2/voices", 200, "application/json", list(json!({ "voices": [{ "voice_id": "x1", "name": "Ann" }] }))),
        ("/api.elevenlabs.io/v1/text-to-speech/a%2Fb/stream/with-timestamps", 200, "application/json", lines.into_bytes()),
        ("/api.elevenlabs.io/v1/text-to-speech/broke/stream/with-timestamps", 429, "application/json", b"{}".to_vec()),
    ])
    .await;
    let (server, dir) = common::start_with(&address).await;
    let voice = Voice::new(&server, &dir).await;
    assert_eq!(voice.read("xai", "Hi.", json!({})).await, (422, json!({ "_tag": "SpeechSynthesisError", "provider": "xai", "reason": "missing-key" })));
    assert_eq!(voice.get("synthesis/xai/models").await.1["error"], "Add your Grok TTS API key in Settings → Voice.");
    for provider in ["xai", "openrouter", "elevenlabs"] {
        voice.post(&format!("cloud/{provider}/key"), json!({ "key": format!("sk-{provider}") })).await;
    }
    let sent = || {
        let calls = calls.lock().unwrap();
        let (_, headers, body) = calls.last().unwrap();
        (headers.clone(), serde_json::from_str::<Value>(body).unwrap_or_default())
    };

    // Two pieces, one after the other.
    let text = format!("{}. {}.", "a".repeat(700), "b".repeat(700));
    let (_, started) = voice.read("xai", &text, json!({ "model": "" })).await;
    let timings = voice.timings(&started["token"]).await;
    assert!((1.1..1.3).contains(&timings["seconds"].as_f64().unwrap()), "{}", timings["seconds"]);
    // Nothing finds words here, so the app estimates them.
    assert_eq!(timings["words"], json!([]));
    assert!(timings["levels"].as_array().unwrap().len() >= 20);
    let spoken: Vec<Value> = calls.lock().unwrap().iter().filter(|(url, ..)| url.ends_with("/v1/tts")).map(|(_, _, body)| serde_json::from_str(body).unwrap()).collect();
    assert_eq!(spoken.len(), 2);
    assert!(spoken.iter().any(|body| body["text"] == format!("{}.", "b".repeat(700))));
    assert_eq!((&spoken[0]["voice_id"], &spoken[0]["output_format"]), (&json!("eve"), &json!({ "codec": "pcm", "sample_rate": 24000 })));
    assert_eq!(sent().0["authorization"], "Bearer sk-xai");
    assert_eq!(voice.get("synthesis/xai/models").await.1["error"], "Grok TTS rejected the API key. Check its permissions and billing.");

    let (_, catalog) = voice.get("synthesis/openrouter/models").await;
    assert_eq!((&catalog["defaultModel"], &catalog["models"][0]), (&json!("qwen/qwen-audio-3.0-tts-flash"), &json!({ "id": "a/one", "name": "a/one", "voices": ["v1", "v2"] })));
    assert_eq!(voice.read("openrouter", "Hi.", json!({ "model": "" })).await.1["reason"], "model-unavailable");
    let (_, started) = voice.read("openrouter", "Hi.", json!({ "model": "a/one" })).await;
    assert_eq!(sent().1, json!({ "input": "Hi.", "model": "a/one", "voice": "v1", "response_format": "pcm" }));
    assert!((0.5..0.6).contains(&voice.timings(&started["token"]).await["seconds"].as_f64().unwrap()));

    let (_, catalog) = voice.get("synthesis/elevenlabs/models").await;
    assert_eq!((&catalog["models"], &catalog["wordTimings"]), (&json!([{ "id": "m1", "name": "One", "voices": ["x1"], "voiceNames": { "x1": "Ann" } }]), &json!("provider")));
    let (_, started) = voice.read("elevenlabs", "Hi you.", json!({ "model": "", "voice": "a/b" })).await;
    let timings = voice.timings(&started["token"]).await;
    assert_eq!(timings["words"], json!([{ "start": 0, "end": 2, "startSeconds": 0.0, "endSeconds": 0.002 }, { "start": 3, "end": 7, "startSeconds": 0.003, "endSeconds": 0.007 }]));
    assert!((timings["seconds"].as_f64().unwrap() - 2.0 * 1152.0 / 44_100.0).abs() < 1e-6);
    assert_eq!((&sent().0["xi-api-key"], &sent().1["model_id"]), (&HeaderValue::from_static("sk-elevenlabs"), &json!("eleven_multilingual_v2")));
    assert_eq!(voice.read("elevenlabs", "Hi.", json!({ "voice": "broke" })).await.1["reason"], "rate-limit");
    assert_eq!(voice.read("openai", "Hi.", json!({})).await.0, 404);
}
