//! Effect RPC over the `/ws` WebSocket, JSON serialization (messages in `zerux_protocol`).
//!
//! On top of plain Effect RPC stream chunks are paced by an Ack window, frames over 48 KB go out in
//! parts when the client asks (`?frameParts`), and a `Pong` is sent after 20 s without output so
//! idle sockets stay open.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State as Extract};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::AbortHandle;
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;
use zerux_protocol::{Exit, FromClient, FromServer, Request, RequestId, frames};

use crate::State;
use crate::auth::Session;
use crate::environment::ORCHESTRATION_PROTOCOL_VERSION;

const HEARTBEAT: Duration = Duration::from_secs(20);

/// Chunks a stream may have sent without an Ack before it waits.
const WINDOW_CHUNKS: usize = 8;
/// Terminal streams also wait once this many bytes are unacknowledged.
const WINDOW_BYTES: usize = 64 * 1024;
/// The largest `?ackWindow` honoured: half the window, so batched Acks never stall a stream.
pub const MAX_ACK_WINDOW: usize = WINDOW_CHUNKS / 2;
/// Small, frequent chunks, windowed by bytes as well and released one per Ack.
const BYTE_WINDOWED: &[&str] = &["terminal.attach", "terminal.observe"];
/// Streams windowed by count even when the client acks one chunk at a time.
const COUNT_WINDOWED: &[&str] = &["subscribeServerConfig", "orchestration.subscribeShell", "orchestration.subscribeThread"];

/// What one socket's requests share.
struct Connection {
    out: mpsc::UnboundedSender<String>,
    /// Chunks one Ack releases on count-windowed streams.
    ack_window: usize,
    windows: Mutex<HashMap<RequestId, Arc<Window>>>,
}

/// Sizes of the chunks the client has not acknowledged yet, oldest first.
struct Window {
    bytes: bool,
    capacity: usize,
    pending: Mutex<VecDeque<usize>>,
    released: Notify,
}

impl Window {
    fn full(&self) -> bool {
        let pending = self.pending.lock().unwrap();
        pending.len() >= self.capacity || (self.bytes && pending.iter().sum::<usize>() >= WINDOW_BYTES)
    }
}

/// Sends the replies of one request.
pub struct Reply {
    id: RequestId,
    connection: Arc<Connection>,
    /// A notification or discarded call: nothing more is sent for it.
    silent: bool,
    /// Its Exit is sent; a call that finishes as it is interrupted ends once.
    ended: AtomicBool,
}

impl Reply {
    /// Sends stream elements, then waits while the client is behind on Acks.
    pub async fn chunk(&self, values: Vec<Value>) {
        if self.silent {
            return;
        }
        let text = FromServer::Chunk { request_id: &self.id, values: &values }.to_text();
        let size = text.len();
        let window = self.connection.windows.lock().unwrap().get(&self.id).cloned();
        // A closed socket drops replies; the request task is aborted with it.
        let _ = self.connection.out.send(text);
        let Some(window) = window else { return };
        window.pending.lock().unwrap().push_back(size);
        // One producer per window, so a stored `notify_one` permit is never lost.
        while window.full() {
            window.released.notified().await;
        }
    }

    fn exit(&self, exit: Exit) {
        if self.ended.swap(true, Ordering::AcqRel) {
            return;
        }
        self.connection.windows.lock().unwrap().remove(&self.id);
        if !self.silent {
            let _ = self.connection.out.send(FromServer::Exit { request_id: &self.id, exit }.to_text());
        }
    }
}

pub async fn upgrade(
    Extract(state): Extract<Arc<State>>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let session = match params.get("wsTicket") {
        Some(ticket) => state.auth.redeem(ticket),
        None => state.auth.session(&headers),
    };
    let Some(session) = session else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(way_closed) = state.auth.way_closed(&headers) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let protocol = params.get("orchestrationProtocol").and_then(|v| v.parse::<u32>().ok());
    if protocol != Some(ORCHESTRATION_PROTOCOL_VERSION) {
        let body = json!({
            "error": "orchestration_protocol_incompatible",
            "orchestrationProtocolVersion": ORCHESTRATION_PROTOCOL_VERSION,
        });
        return (StatusCode::UPGRADE_REQUIRED, Json(body)).into_response();
    }
    let ack_window = params.get("ackWindow").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, MAX_ACK_WINDOW);
    let parts = params.contains_key("frameParts");
    ws.on_upgrade(move |socket| serve(socket, state, session, way_closed, ack_window, parts))
}

async fn serve(socket: WebSocket, state: Arc<State>, session: Session, way_closed: CancellationToken, ack_window: usize, parts: bool) {
    let (sink, mut incoming) = socket.split();
    let (out, outbox) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(write(sink, outbox, parts));
    let connection = Arc::new(Connection { out, ack_window, windows: Mutex::default() });
    let mut running: HashMap<RequestId, (AbortHandle, Arc<Reply>)> = HashMap::new();
    // Per terminal, resolves when the last write read so far is done.
    let mut writes: HashMap<String, oneshot::Receiver<()>> = HashMap::new();
    let _connected = state.auth.connected(&state.projects.store, &session.id);
    'read: loop {
        let frame = tokio::select! {
            // A device that was revoked is cut off at once, with what it had still to read.
            () = session.revoked.cancelled() => {
                writer.abort();
                break;
            }
            () = way_closed.cancelled() => {
                writer.abort();
                break;
            }
            next = incoming.next() => match next {
                Some(Ok(frame)) => frame,
                _ => break,
            },
        };
        let text = match frame {
            Message::Text(text) => text,
            Message::Close(_) => break,
            _ => continue,
        };
        let messages = match zerux_protocol::message::parse_frame(&text) {
            Ok(messages) => messages,
            Err(error) => {
                let defect = FromServer::Defect { defect: Value::String(format!("Invalid message: {error}")) };
                let _ = connection.out.send(defect.to_text());
                continue;
            }
        };
        running.retain(|_, (task, _)| !task.is_finished());
        for message in messages {
            match message {
                FromClient::Request(request) => {
                    if running.contains_key(&request.id) {
                        continue;
                    }
                    let reply = Arc::new(start(&connection, &request));
                    // Requests run at the same time, but keys must reach a shell as they were typed.
                    let turn = (request.tag == "terminal.write").then(|| {
                        let (done, next) = oneshot::channel();
                        let terminal = json!([request.payload["threadId"], request.payload["terminalId"]]).to_string();
                        (writes.insert(terminal, next), done)
                    });
                    let work = run(Arc::clone(&state), session.clone(), request, Arc::clone(&reply));
                    let task = tokio::spawn(async move {
                        let _done = match turn {
                            Some((before, done)) => {
                                if let Some(before) = before {
                                    let _ = before.await;
                                }
                                Some(done)
                            }
                            None => None,
                        };
                        work.await;
                    });
                    running.insert(reply.id.clone(), (task.abort_handle(), reply));
                }
                FromClient::Ack { request_id } => acknowledge(&connection, &request_id),
                FromClient::Interrupt { request_id } => {
                    if let Some((task, reply)) = running.remove(&request_id) {
                        task.abort();
                        reply.exit(Exit::interrupted());
                    }
                }
                FromClient::Ping => {
                    let _ = connection.out.send(FromServer::Pong.to_text());
                }
                FromClient::Eof => break 'read,
            }
        }
    }
    for (task, _) in running.into_values() {
        task.abort();
    }
    drop(connection);
    let _ = writer.await;
}

/// The client has read chunks of a stream: frees their room in its window.
fn acknowledge(connection: &Connection, request_id: &RequestId) {
    let Some(window) = connection.windows.lock().unwrap().get(request_id).cloned() else { return };
    // Terminal chunks are released one per Ack, so a large chunk cannot over-credit the byte cap.
    let release = if window.bytes { 1 } else { connection.ack_window };
    {
        let mut pending = window.pending.lock().unwrap();
        let release = release.min(pending.len());
        pending.drain(..release);
    }
    window.released.notify_one();
}

/// The reply of a new request, with the Ack window its stream (if it is one) will use.
fn start(connection: &Arc<Connection>, request: &Request) -> Reply {
    let silent = request.is_notification || request.discard;
    let reply = Reply { id: request.id.clone(), connection: Arc::clone(connection), silent, ended: AtomicBool::new(false) };
    if !silent {
        let bytes = BYTE_WINDOWED.contains(&request.tag.as_str());
        // Without batched Acks, Effect's own rule holds: one chunk, then wait for its Ack.
        let windowed = bytes || COUNT_WINDOWED.contains(&request.tag.as_str()) || connection.ack_window > 1;
        let window = Window {
            bytes,
            capacity: if windowed { WINDOW_CHUNKS } else { 1 },
            pending: Mutex::default(),
            released: Notify::new(),
        };
        connection.windows.lock().unwrap().insert(request.id.clone(), Arc::new(window));
    }
    reply
}

async fn run(state: Arc<State>, session: Session, request: Request, reply: Arc<Reply>) {
    if request.discard && !request.is_notification {
        // Acknowledged once it starts; its outcome is not sent.
        let id = &request.id;
        let _ = reply.connection.out.send(FromServer::Exit { request_id: id, exit: Exit::Success { value: Value::Null } }.to_text());
    }
    let exit = crate::methods::dispatch(state, session, &request.tag, request.payload, &reply).await;
    reply.exit(exit);
}

/// Writes outgoing frames in order, in parts when asked, with a heartbeat while idle.
async fn write(mut sink: SplitSink<WebSocket, Message>, mut outbox: mpsc::UnboundedReceiver<String>, parts: bool) {
    let mut idle = Instant::now() + HEARTBEAT;
    loop {
        let text = tokio::select! {
            next = outbox.recv() => match next {
                Some(text) => text,
                None => break,
            },
            () = sleep_until(idle) => FromServer::Pong.to_text(),
        };
        let frames = if parts { frames::split(text, frames::PART_BYTES) } else { vec![text] };
        for frame in frames {
            if sink.send(Message::Text(frame.into())).await.is_err() {
                return;
            }
        }
        idle = Instant::now() + HEARTBEAT;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection(ack_window: usize) -> (Arc<Connection>, mpsc::UnboundedReceiver<String>) {
        let (out, outbox) = mpsc::unbounded_channel();
        (Arc::new(Connection { out, ack_window, windows: Mutex::default() }), outbox)
    }

    /// Starts `tag` and has it send `count` chunks of `size` bytes as fast as its window allows.
    fn stream(connection: &Arc<Connection>, tag: &str, count: usize, size: usize) -> RequestId {
        let request: Request = serde_json::from_value(json!({ "_tag": "Request", "id": 1, "tag": tag })).unwrap();
        let reply = start(connection, &request);
        tokio::spawn(async move {
            for _ in 0..count {
                reply.chunk(vec![Value::String("x".repeat(size))]).await;
            }
        });
        request.id
    }

    /// How many frames arrive before the stream stops for Acks.
    async fn sent(outbox: &mut mpsc::UnboundedReceiver<String>) -> usize {
        let mut n = 0;
        while tokio::time::timeout(Duration::from_millis(50), outbox.recv()).await.is_ok() {
            n += 1;
        }
        n
    }

    #[tokio::test]
    async fn without_batched_acks_each_chunk_waits_for_its_ack() {
        let (connection, mut outbox) = connection(1);
        let id = stream(&connection, "provider.install.subscribe", 5, 10);
        assert_eq!(sent(&mut outbox).await, 1);
        acknowledge(&connection, &id);
        assert_eq!(sent(&mut outbox).await, 1);
    }

    #[tokio::test]
    async fn batched_acks_release_a_window_of_chunks() {
        let (connection, mut outbox) = connection(4);
        let id = stream(&connection, "orchestration.subscribeThread", 20, 10);
        assert_eq!(sent(&mut outbox).await, WINDOW_CHUNKS);
        acknowledge(&connection, &id);
        assert_eq!(sent(&mut outbox).await, 4);
    }

    #[tokio::test]
    async fn terminal_streams_also_wait_on_bytes_and_release_one_chunk_per_ack() {
        let (connection, mut outbox) = connection(4);
        let id = stream(&connection, "terminal.attach", 10, 40 * 1024);
        assert_eq!(sent(&mut outbox).await, 2);
        acknowledge(&connection, &id);
        assert_eq!(sent(&mut outbox).await, 1);
    }
}
