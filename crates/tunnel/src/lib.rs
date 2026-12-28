//! What a computer's Zerux and `zerux-connect` say to each other over one WebSocket: messages
//! about the account as text, and the connections of other devices, many at once, as bytes.

use std::io;
use std::task::Poll;
use std::time::Duration;

use bytes::Bytes;
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot};
use tokio_util::compat::{FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};
use tokio_util::io::{CopyToBytes, SinkWriter, StreamReader};
use tokio_util::sync::PollSender;

const PING: Duration = Duration::from_secs(10);
/// Longer than this without a word from the other side means that it is gone.
const SILENCE: Duration = Duration::from_secs(30);
/// Connections one computer serves at once.
const MAX_STREAMS: usize = 256;

/// A computer signed in to the account.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub environment_id: String,
    pub name: String,
    pub os: String,
    pub online: bool,
    /// When it signed in, in milliseconds since 1970.
    pub linked_at: i64,
    /// Where the others open it, while it lets them.
    pub url: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ToDevice {
    /// Whole again after each change.
    State { email: String, own: String, devices: Vec<Device> },
    /// Another computer of the account wants in: answer with a code for it.
    Pair { request: u64, device: String, name: String },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ToService {
    /// Whether the other computers may use this one.
    Reachable { allowed: bool },
    /// `approval`: the user there has still to let the other computer in.
    Paired { request: u64, code: String, approval: bool },
}

/// What a WebSocket carries; each side's library has a type of its own for it.
pub enum Frame {
    Text(String),
    Data(Bytes),
    Ping,
    /// An answer to a ping, or anything else that only shows that the other side lives.
    Alive,
}

pub trait Connection: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Connection for T {}

type Opened = oneshot::Sender<io::Result<Box<dyn Connection>>>;

/// Opens connections to the other side, and sends it messages.
#[derive(Clone)]
pub struct Handle {
    opens: mpsc::Sender<Opened>,
    texts: mpsc::UnboundedSender<String>,
}

impl Handle {
    pub async fn open(&self) -> io::Result<Box<dyn Connection>> {
        let gone = |_| io::Error::from(io::ErrorKind::NotConnected);
        let (reply, opened) = oneshot::channel();
        self.opens.send(reply).await.map_err(|_| gone(()))?;
        opened.await.map_err(|_| gone(()))?
    }

    pub fn send(&self, message: &impl Serialize) {
        let _ = self.texts.send(serde_json::to_string(message).expect("a message is JSON"));
    }
}

pub enum Event {
    Message(String),
    /// A connection the other side opened.
    Connection(Box<dyn Connection>),
}

/// Runs a tunnel over the socket until dropping `Events` or losing the socket ends it.
/// The service opens the connections, so it is the one with `opens`.
pub fn run<S, E>(socket: S, opens: bool) -> (Handle, mpsc::UnboundedReceiver<Event>)
where
    S: Stream<Item = Result<Frame, E>> + Sink<Frame> + Send + 'static,
    E: Send,
{
    let (open, wanted) = mpsc::channel(16);
    let (texts, said) = mpsc::unbounded_channel();
    let (events, received) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let closed = events.clone();
        tokio::select! {
            () = closed.closed() => {}
            () = drive(socket, opens, wanted, said, events) => {}
        }
    });
    (Handle { opens: open, texts }, received)
}

async fn drive<S, E>(socket: S, opens: bool, mut wanted: mpsc::Receiver<Opened>, mut said: mpsc::UnboundedReceiver<String>, events: mpsc::UnboundedSender<Event>)
where
    S: Stream<Item = Result<Frame, E>> + Sink<Frame>,
{
    let (mut sink, stream) = socket.split();
    // Without a limit: a full queue would hold back the answers the other side waits for.
    // The windows of the connections limit what can be under way.
    let (arrived, bytes_in) = mpsc::unbounded_channel::<io::Result<Bytes>>();
    let (send, mut bytes_out) = mpsc::channel::<Bytes>(16);

    let read = async {
        let mut stream = std::pin::pin!(stream);
        while let Ok(Some(Ok(frame))) = tokio::time::timeout(SILENCE, stream.next()).await {
            let sent = match frame {
                Frame::Text(text) => events.send(Event::Message(text)).is_ok(),
                Frame::Data(bytes) => arrived.send(Ok(bytes)).is_ok(),
                Frame::Ping | Frame::Alive => true,
            };
            if !sent {
                return;
            }
        }
    };
    let write = async {
        let mut ping = tokio::time::interval(PING);
        loop {
            let frame = tokio::select! {
                Some(text) = said.recv() => Frame::Text(text),
                Some(bytes) = bytes_out.recv() => Frame::Data(bytes),
                _ = ping.tick() => Frame::Ping,
            };
            if !matches!(tokio::time::timeout(SILENCE, sink.send(frame)).await, Ok(Ok(()))) {
                return;
            }
        }
    };
    let connections = async {
        let reader = StreamReader::new(tokio_stream::wrappers::UnboundedReceiverStream::new(bytes_in));
        let sender = PollSender::new(send).sink_map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe));
        let transport = tokio::io::join(reader, SinkWriter::new(CopyToBytes::new(sender)));
        let mut config = yamux::Config::default();
        config.set_max_num_streams(MAX_STREAMS);
        config.set_max_connection_receive_window(Some(256 * 1024 * (MAX_STREAMS + 64)));
        let mode = if opens { yamux::Mode::Client } else { yamux::Mode::Server };
        let mut session = yamux::Connection::new(transport.compat(), config, mode);
        let mut next: Option<Opened> = None;
        std::future::poll_fn(|cx| {
            loop {
                if next.is_none() {
                    if let Poll::Ready(Some(reply)) = wanted.poll_recv(cx) {
                        next = Some(reply);
                    }
                }
                if next.is_some() {
                    if let Poll::Ready(opened) = session.poll_new_outbound(cx) {
                        let opened = opened.map(|stream| Box::new(stream.compat()) as Box<dyn Connection>).map_err(io::Error::other);
                        let _ = next.take().expect("one is wanted").send(opened);
                        continue;
                    }
                }
                match session.poll_next_inbound(cx) {
                    Poll::Ready(Some(Ok(stream))) => {
                        // As many as `MAX_STREAMS` at most.
                        let _ = events.send(Event::Connection(Box::new(stream.compat())));
                    }
                    Poll::Ready(_) => return Poll::Ready(()),
                    Poll::Pending => return Poll::Pending,
                }
            }
        })
        .await;
    };
    tokio::select! {
        () = read => {}
        () = write => {}
        () = connections => {}
    }
}
