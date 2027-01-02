//! `/ws/voice`: one recording, written down while it comes in. Each piece of audio is answered with
//! what is known so far, in order.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State as Extract};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use super::routes::LARGEST_OPTIONS;
use super::service::{Live, Options};
use super::sound::{self, Encoding};
use crate::State;

const LARGEST_CHUNK: usize = 64_000;
/// A recording sends all the time. Behind a proxy silence is the only sign that the other side left.
const IDLE: Duration = Duration::from_secs(15);
/// With audio still to be answered the model may just be slow; after this many it is stuck.
const STALLED: usize = 8;
/// How long work on a recording that was given up may still take.
const LAST_WORK: Duration = Duration::from_millis(2500);

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Command {
    #[serde(rename_all = "camelCase")]
    Start {
        options: Options,
        #[serde(default)]
        audio_encoding: Option<String>,
        #[serde(default)]
        partial_text: Option<bool>,
    },
    Finish,
}

pub async fn upgrade(Extract(state): Extract<Arc<State>>, Query(params): Query<HashMap<String, String>>, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    let session = match params.get("wsTicket") {
        Some(ticket) => state.auth.redeem(ticket),
        None => state.auth.session(&headers),
    };
    let Some(session) = session else { return StatusCode::UNAUTHORIZED.into_response() };
    let Some(way_closed) = state.auth.way_closed(&headers) else { return StatusCode::FORBIDDEN.into_response() };
    ws.on_upgrade(async move |socket| {
        tokio::select! {
            () = session.revoked.cancelled() => {}
            () = way_closed.cancelled() => {}
            () = serve(state, socket) => {}
        }
    })
}

async fn serve(state: Arc<State>, socket: WebSocket) {
    let (sink, mut incoming) = socket.split();
    let (frames, pending) = mpsc::channel::<Message>(2);
    let left = CancellationToken::new();
    // Dropped with this function, however it ends.
    let _leaves = left.clone().drop_guard();
    let traffic = Arc::new(Traffic::default());
    let recording = Recording { state, sink, live: None, encoding: Encoding::Float32, partial: true, left };
    // A task of its own: work under way is let end when the user leaves, or the model would have to
    // be loaded again.
    let mut work = tokio::spawn(recording.run(pending, Arc::clone(&traffic)));
    let read = async {
        while let Some(Ok(frame)) = incoming.next().await {
            match frame {
                Message::Close(_) => return,
                Message::Text(_) | Message::Binary(_) => {}
                _ => continue,
            }
            traffic.unanswered.fetch_add(1, Ordering::Relaxed);
            traffic.moved.notify_one();
            if frames.send(frame).await.is_err() {
                break;
            }
        }
        std::future::pending().await
    };
    let ended = tokio::select! {
        () = read => false,
        () = traffic.stalled() => false,
        _ = &mut work => true,
    };
    if ended {
        // What is still on its way is read, or the connection would break before the last message arrives.
        let rest = async { while let Some(Ok(_)) = incoming.next().await {} };
        let _ = tokio::time::timeout(Duration::from_secs(5), rest).await;
    }
}

#[derive(Default)]
struct Traffic {
    unanswered: AtomicUsize,
    moved: Notify,
}

impl Traffic {
    /// Returns when the other side seems gone, or the model stuck.
    async fn stalled(&self) {
        let mut silent = 0;
        loop {
            if tokio::time::timeout(IDLE, self.moved.notified()).await.is_ok() {
                silent = 0;
                continue;
            }
            silent += 1;
            if self.unanswered.load(Ordering::Relaxed) == 0 || silent >= STALLED {
                return;
            }
        }
    }
}

struct Recording {
    state: Arc<State>,
    sink: SplitSink<WebSocket, Message>,
    live: Option<Live>,
    encoding: Encoding,
    partial: bool,
    left: CancellationToken,
}

/// Ends the recording with a message for the user.
type Ended = Option<String>;

const FAILED: &str = "Live transcription failed. Please try recording again.";

/// `work` unless the user left and it does not end soon.
async fn while_there<T>(left: &CancellationToken, work: impl Future<Output = T>) -> Option<T> {
    let given_up = async {
        left.cancelled().await;
        tokio::time::sleep(LAST_WORK).await;
    };
    tokio::select! {
        done = work => Some(done),
        () = given_up => None,
    }
}

impl Recording {
    async fn run(mut self, mut pending: mpsc::Receiver<Message>, traffic: Arc<Traffic>) {
        loop {
            let frame = tokio::select! {
                biased;
                () = self.left.cancelled() => return,
                frame = pending.recv() => frame,
            };
            let Some(frame) = frame else { return };
            let close = match self.take(frame).await {
                Ok(None) => {
                    traffic.unanswered.fetch_sub(1, Ordering::Relaxed);
                    traffic.moved.notify_one();
                    continue;
                }
                Ok(Some(text)) => {
                    self.send(json!({ "type": "finished", "text": text })).await;
                    CloseFrame { code: 1000, reason: "".into() }
                }
                Err(message) => {
                    self.send(json!({ "type": "error", "message": message })).await;
                    CloseFrame { code: 1008, reason: "Speech stream ended".into() }
                }
            };
            let _ = self.sink.send(Message::Close(Some(close))).await;
            return;
        }
    }

    async fn send(&mut self, event: Value) {
        let _ = self.sink.send(Message::Text(event.to_string().into())).await;
    }

    /// The text once the recording is finished.
    async fn take(&mut self, frame: Message) -> Result<Ended, &'static str> {
        let failed = |error: &dyn std::fmt::Debug| {
            eprintln!("[speech] live transcription failed: {error:?}");
            FAILED
        };
        let audio = match frame {
            Message::Binary(audio) => audio,
            Message::Text(text) => {
                if text.len() > LARGEST_OPTIONS {
                    return Err("Invalid speech stream command.");
                }
                // A command that cannot be read fails like the work it asks for.
                match serde_json::from_str(&text).map_err(|error| failed(&error))? {
                    Command::Start { .. } if self.live.is_some() => return Err("Speech stream already started."),
                    Command::Start { options, audio_encoding, partial_text } => {
                        self.encoding = match audio_encoding.as_deref() {
                            None | Some("float32") => Encoding::Float32,
                            Some("pcm16") => Encoding::Pcm16,
                            Some(other) => return Err(failed(&other)),
                        };
                        self.partial = partial_text.unwrap_or(true);
                        if !options.fits() {
                            return Err(failed(&"options out of bounds"));
                        }
                        let live = while_there(&self.left, Live::start(&self.state, options)).await.ok_or(FAILED)?;
                        self.live = Some(live.map_err(|error| failed(&error))?);
                        self.send(json!({ "type": "ready" })).await;
                        return Ok(None);
                    }
                    Command::Finish => {
                        let live = self.live.take().ok_or("Start speech transcription before finishing.")?;
                        let text = while_there(&self.left, live.finish()).await.ok_or(FAILED)?;
                        return text.map(Some).map_err(|error| failed(&error));
                    }
                }
            }
            _ => return Ok(None),
        };
        if audio.len() > LARGEST_CHUNK {
            return Err("Speech audio chunk is too large.");
        }
        let live = self.live.as_mut().ok_or("Start speech transcription before sending audio.")?;
        let pcm = sound::decode(&audio, self.encoding).ok_or_else(|| failed(&"audio that cannot be read"))?;
        let update = while_there(&self.left, live.feed(pcm)).await.ok_or(FAILED)?.map_err(|error| failed(&error))?;
        let text = update.text.filter(|_| self.partial);
        self.send(json!({ "type": "update", "revision": update.revision, "text": text })).await;
        Ok(None)
    }
}
