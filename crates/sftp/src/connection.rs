//! `sftp-connection-pool.ts`: one live SFTP session per key, closed after ten idle minutes,
//! connected and authenticated the way ssh2 does with the app's config (none, keys, agent; no
//! password or keyboard-interactive prompts, any host key accepted).

use crate::endpoint::{open_sftp_connect_plan, proxy_spawn_args, ConnectPlan, SftpEndpoint};
use futures::future::{BoxFuture, FutureExt, Shared};
use russh::client::{self, AuthResult, Handle};
use russh::keys::{decode_secret_key, PrivateKeyWithHashAlg};
use russh::MethodKind;
use russh_sftp::client::SftpSession;
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::process::{Child, ChildStdin, ChildStdout};

const IDLE_CLOSE: Duration = Duration::from_secs(10 * 60);
const READY_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_PARTIAL_SUCCESS_STAGES: usize = 4;

/// Turns away a server whose key is not the one `~/.ssh/known_hosts` has for it. A server that is
/// not in there is let through.
pub struct KnownHosts {
    host: String,
    port: u16,
}

impl client::Handler for KnownHosts {
    type Error = russh::Error;
    async fn check_server_key(&mut self, key: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        if let russh::keys::PublicKeyOrCertificate::PublicKey { key, .. } = key
            && let Err(error @ russh::keys::Error::KeyChanged { .. }) = russh::keys::check_known_hosts(&self.host, self.port, key)
        {
            return Err(error.into());
        }
        Ok(true)
    }
}

/// The SFTP channel plus its SSH client, which root writes need for `exec`.
pub struct SftpConnection {
    pub handle: Handle<KnownHosts>,
    pub sftp: SftpSession,
    proxy: Mutex<Option<Child>>,
}

impl SftpConnection {
    async fn close(&self) {
        let _ = self.sftp.close().await;
        let _ = self.handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
        if let Some(mut child) = self.proxy.lock().unwrap().take() {
            let _ = child.start_kill();
        }
    }
}

type Ready = Shared<BoxFuture<'static, Result<Arc<SftpConnection>, String>>>;

struct PooledConnection {
    id: u64,
    ready: Ready,
    idle_timer: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Default)]
struct PoolState {
    next_id: u64,
    connections: HashMap<String, PooledConnection>,
}

#[derive(Clone, Default)]
pub struct SftpConnectionPool {
    state: Arc<Mutex<PoolState>>,
}

impl SftpConnectionPool {
    pub async fn acquire(&self, key: &str, endpoint: &SftpEndpoint) -> Result<Arc<SftpConnection>, String> {
        let (id, ready) = {
            let mut state = self.state.lock().unwrap();
            let stale = state.connections.get(key).is_some_and(|entry| {
                matches!(entry.ready.peek(), Some(Ok(connection)) if connection.handle.is_closed())
            });
            if stale && let Some(entry) = state.connections.remove(key) {
                close_entry(entry);
            }
            if !state.connections.contains_key(key) {
                state.next_id += 1;
                let id = state.next_id;
                let ready = open(endpoint.clone()).boxed().shared();
                state.connections.insert(key.to_owned(), PooledConnection { id, ready, idle_timer: None });
            }
            let entry = state.connections.get_mut(key).unwrap();
            if let Some(timer) = entry.idle_timer.take() {
                timer.abort();
            }
            let pool = self.clone();
            let (timer_key, timer_id) = (key.to_owned(), entry.id);
            entry.idle_timer = Some(tokio::spawn(async move {
                tokio::time::sleep(IDLE_CLOSE).await;
                pool.close_if(&timer_key, timer_id);
            }));
            (entry.id, entry.ready.clone())
        };
        let result = ready.await;
        if result.is_err() {
            // A failed connection leaves the pool so the next call retries.
            self.close_if(key, id);
        }
        result
    }

    fn close_if(&self, key: &str, id: u64) {
        let mut state = self.state.lock().unwrap();
        if state.connections.get(key).is_some_and(|entry| entry.id == id)
            && let Some(entry) = state.connections.remove(key)
        {
            close_entry(entry);
        }
    }

    /// Closes every connection whose key starts with `prefix`.
    pub fn close_matching(&self, prefix: &str) {
        let mut state = self.state.lock().unwrap();
        let keys: Vec<String> = state.connections.keys().filter(|k| k.starts_with(prefix)).cloned().collect();
        for key in keys {
            if let Some(entry) = state.connections.remove(&key) {
                close_entry(entry);
            }
        }
    }

    pub fn close_all(&self) {
        self.close_matching("");
    }
}

fn close_entry(entry: PooledConnection) {
    if let Some(timer) = entry.idle_timer {
        timer.abort();
    }
    let ready = entry.ready;
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn(async move {
            if let Ok(connection) = ready.await {
                connection.close().await;
            }
        });
    }
}

/// A ProxyCommand/ProxyJump process carrying the SSH stream on its stdio.
struct ProxyStream {
    stdout: ChildStdout,
    stdin: ChildStdin,
}

impl AsyncRead for ProxyStream {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stdout).poll_read(cx, buf)
    }
}

impl AsyncWrite for ProxyStream {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.stdin).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stdin).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stdin).poll_shutdown(cx)
    }
}

fn client_config() -> Arc<client::Config> {
    Arc::new(client::Config { keepalive_interval: Some(Duration::from_secs(15)), ..Default::default() })
}

/// Node's `net.connect` error spelling.
fn tcp_error(error: &std::io::Error, ip: &str, port: u32) -> String {
    let code = match error.kind() {
        std::io::ErrorKind::ConnectionRefused => "ECONNREFUSED",
        std::io::ErrorKind::TimedOut => "ETIMEDOUT",
        std::io::ErrorKind::HostUnreachable => "EHOSTUNREACH",
        std::io::ErrorKind::NetworkUnreachable => "ENETUNREACH",
        std::io::ErrorKind::ConnectionReset => "ECONNRESET",
        _ => return format!("connect {error} {ip}:{port}"),
    };
    format!("connect {code} {ip}:{port}")
}

async fn open(endpoint: SftpEndpoint) -> Result<Arc<SftpConnection>, String> {
    let label = endpoint.label.clone();
    let plan = open_sftp_connect_plan(&endpoint);
    connect(plan).await.map_err(|message| format!("{label}: {message}"))
}

async fn connect(plan: ConnectPlan) -> Result<Arc<SftpConnection>, String> {
    // ssh2 parses the first key up front and refuses to connect when it cannot.
    if let Some(first) = plan.keys.first() {
        let text = String::from_utf8_lossy(&first.contents);
        if let Err(error) = decode_secret_key(&text, None) {
            let detail = match error {
                russh::keys::Error::KeyIsEncrypted => "Encrypted private OpenSSH key detected, but no passphrase given".to_owned(),
                other => other.to_string(),
            };
            return Err(format!("Cannot parse privateKey: {detail}"));
        }
    }
    let config = client_config();
    let mut proxy_child = None;
    let known = KnownHosts { host: plan.host.clone(), port: plan.port as u16 };
    let handshake = async {
        let handle = match &plan.proxy {
            Some(proxy) => {
                let (program, args) = proxy_spawn_args(proxy, &plan.host, plan.port, &plan.username);
                let mut child = tokio::process::Command::new(program)
                    .args(args)
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .kill_on_drop(true)
                    .spawn()
                    .map_err(|e| format!("spawn {e}"))?;
                if let Some(stderr) = child.stderr.take() {
                    tokio::spawn(async move {
                        use tokio::io::AsyncBufReadExt;
                        let mut lines = tokio::io::BufReader::new(stderr).lines();
                        while let Ok(Some(line)) = lines.next_line().await {
                            let line = line.trim_end();
                            if !line.is_empty() {
                                eprintln!("[ssh-proxy-command] {line}");
                            }
                        }
                    });
                }
                let stream = ProxyStream { stdout: child.stdout.take().unwrap(), stdin: child.stdin.take().unwrap() };
                proxy_child = Some(child);
                client::connect_stream(config, stream, known).await.map_err(|e| e.to_string())?
            }
            None => {
                let addrs: Vec<_> = tokio::net::lookup_host((plan.host.as_str(), plan.port as u16))
                    .await
                    .map_err(|_| format!("getaddrinfo ENOTFOUND {}", plan.host))?
                    .collect();
                let mut last_error = format!("getaddrinfo ENOTFOUND {}", plan.host);
                let mut socket = None;
                for addr in addrs {
                    match tokio::net::TcpStream::connect(addr).await {
                        Ok(s) => {
                            socket = Some(s);
                            break;
                        }
                        Err(e) => last_error = tcp_error(&e, &addr.ip().to_string(), plan.port),
                    }
                }
                let socket = socket.ok_or(last_error)?;
                client::connect_stream(config, socket, known).await.map_err(|e| e.to_string())?
            }
        };
        Ok::<_, String>(handle)
    };
    let mut handle = tokio::time::timeout(READY_TIMEOUT, async {
        let mut handle = handshake.await?;
        authenticate(&mut handle, &plan).await?;
        Ok::<_, String>(handle)
    })
    .await
    .map_err(|_| "Timed out while waiting for handshake".to_owned())??;
    let channel = handle.channel_open_session().await.map_err(|e| e.to_string())?;
    channel.request_subsystem(true, "sftp").await.map_err(|e| e.to_string())?;
    let sftp = SftpSession::new(channel.into_stream()).await.map_err(|e| e.to_string())?;
    // ssh2 has no per-request timeout; keep a generous one so a dead server still surfaces.
    sftp.set_timeout(600);
    let _ = &mut handle;
    Ok(Arc::new(SftpConnection { handle, sftp, proxy: Mutex::new(proxy_child) }))
}

#[derive(Clone, Copy, PartialEq)]
enum Attempt {
    None,
    Key(usize),
    Agent,
}

fn method_of(attempt: Attempt) -> MethodKind {
    match attempt {
        Attempt::None => MethodKind::None,
        Attempt::Key(_) | Attempt::Agent => MethodKind::PublicKey,
    }
}

async fn authenticate(handle: &mut Handle<KnownHosts>, plan: &ConnectPlan) -> Result<(), String> {
    let user = plan.username.clone();
    let full_queue = || {
        let mut queue = vec![Attempt::None];
        queue.extend((0..plan.keys.len()).map(Attempt::Key));
        if plan.agent.is_some() {
            queue.push(Attempt::Agent);
        }
        queue
    };
    let mut queue = full_queue();
    queue.reverse();
    let mut partial_stages_left = MAX_PARTIAL_SUCCESS_STAGES;
    while let Some(attempt) = queue.pop() {
        let result = match attempt {
            Attempt::None => Some(handle.authenticate_none(user.clone()).await.map_err(|e| e.to_string())?),
            Attempt::Key(index) => {
                let text = String::from_utf8_lossy(&plan.keys[index].contents);
                match decode_secret_key(&text, None) {
                    // ssh2: "Skipping invalid key auth attempt".
                    Err(_) => None,
                    Ok(key) => {
                        let hash = if key.algorithm().is_rsa() {
                            handle.best_supported_rsa_hash().await.ok().flatten().flatten()
                        } else {
                            None
                        };
                        let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
                        Some(handle.authenticate_publickey(user.clone(), key).await.map_err(|e| e.to_string())?)
                    }
                }
            }
            Attempt::Agent => agent_auth(handle, plan, &user).await?,
        };
        match result {
            Some(AuthResult::Success) => return Ok(()),
            Some(AuthResult::Failure { remaining_methods, partial_success }) if partial_success && partial_stages_left > 0 => {
                partial_stages_left -= 1;
                let offered: Vec<MethodKind> = remaining_methods.iter().copied().collect();
                queue = full_queue()
                    .into_iter()
                    .filter(|a| *a != Attempt::None && offered.contains(&method_of(*a)))
                    .collect();
                queue.reverse();
            }
            _ => {}
        }
    }
    Err("All configured authentication methods failed".into())
}

/// ssh2's agent method: every agent identity (IdentitiesOnly-filtered) in turn.
async fn agent_auth(handle: &mut Handle<KnownHosts>, plan: &ConnectPlan, user: &str) -> Result<Option<AuthResult>, String> {
    let Some(agent) = &plan.agent else { return Ok(None) };
    use russh::keys::agent::client::AgentClient;
    #[cfg(unix)]
    let connected = AgentClient::connect_uds(&agent.socket).await;
    #[cfg(windows)]
    let connected = AgentClient::connect_named_pipe(&agent.socket).await;
    let Ok(mut client) = connected else { return Ok(None) };
    let Ok(identities) = client.request_identities().await else { return Ok(None) };
    let mut last = None;
    for identity in identities {
        let russh::keys::agent::AgentIdentity::PublicKey { key, .. } = identity else { continue };
        if let Some(allowed) = &agent.allowed_keys
            && !allowed.iter().any(|k| k.key_data() == key.key_data())
        {
            continue;
        }
        let hash = if key.algorithm().is_rsa() { handle.best_supported_rsa_hash().await.ok().flatten().flatten() } else { None };
        match handle.authenticate_publickey_with(user.to_owned(), key, hash, &mut client).await {
            Ok(AuthResult::Success) => return Ok(Some(AuthResult::Success)),
            Ok(failure) => {
                let partial = matches!(failure, AuthResult::Failure { partial_success: true, .. });
                last = Some(failure);
                if partial {
                    break;
                }
            }
            Err(_) => continue,
        }
    }
    Ok(last)
}

/// Runs `command`, writes `stdin` and closes it; stdout is discarded.
pub async fn exec_with_stdin(connection: &SftpConnection, command: &str, stdin: &str) -> Result<(Option<u32>, String), String> {
    let mut channel = connection.handle.channel_open_session().await.map_err(|e| e.to_string())?;
    channel.exec(true, command.as_bytes().to_vec()).await.map_err(|e| e.to_string())?;
    channel.data(stdin.as_bytes()).await.map_err(|e| e.to_string())?;
    channel.eof().await.map_err(|e| e.to_string())?;
    let mut stderr = Vec::new();
    let mut exit_code = None;
    while let Some(message) = channel.wait().await {
        match message {
            russh::ChannelMsg::ExtendedData { data, ext: 1 } => stderr.extend_from_slice(&data),
            russh::ChannelMsg::ExitStatus { exit_status } => exit_code = Some(exit_status),
            russh::ChannelMsg::Close => break,
            _ => {}
        }
    }
    Ok((exit_code, String::from_utf8_lossy(&stderr).into_owned()))
}
