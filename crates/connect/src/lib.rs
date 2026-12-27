//! Lets the computers of one Google account use each other's Zerux.
//!
//! Each computer signs in with Google and keeps a tunnel open to here. A new one waits until a
//! computer of the account lets it in, so the Google account alone opens nothing. Each computer
//! has a host name of its own, whose requests go through its tunnel. A web server in front takes
//! HTTPS; `docs/account-server.md` tells how to set that up.

mod certificates;
mod google;
mod proxy;
mod store;

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, oneshot};
use url::Url;
use zerux_tunnel::{Device, Event, Frame, Handle, ToDevice, ToService};

use certificates::Certificates;
pub use google::Client as Google;
use store::{Computer, Store};

/// How long the user may take with Google.
const SIGN_IN: Duration = Duration::from_secs(600);
/// How long a finished sign-in waits for the computer to fetch it.
const FETCH: Duration = Duration::from_secs(60);
const MAX_SIGN_INS: usize = 1000;
const ANSWER: Duration = Duration::from_secs(10);
/// A computer not seen for this long is forgotten.
const FORGET_DAYS: i64 = 90;

pub struct Options {
    /// The address the computers sign in at; theirs are names under it.
    pub url: Url,
    pub listen: SocketAddr,
    pub data_dir: PathBuf,
    pub google: Google,
    /// The Google accounts that may sign in.
    pub allowed: Vec<String>,
    /// Where to keep a certificate for each computer. None when the web server has one for all.
    pub certificates: Option<PathBuf>,
}

struct SignIn {
    /// Of a secret only the computer that asked knows.
    challenge: String,
    /// The computer's own mark, returned to it.
    state: String,
    port: Option<u16>,
    since: Instant,
}

struct SignedIn {
    challenge: String,
    person: google::Person,
    since: Instant,
}

/// The tunnel of a computer.
struct Link {
    number: u64,
    handle: Handle,
    /// Dropped to end it.
    _end: oneshot::Sender<()>,
}

struct Service {
    url: Url,
    domain: String,
    google: Google,
    allowed: Vec<String>,
    http: reqwest::Client,
    store: Store,
    certificates: Option<Certificates>,
    /// Wakes the task that gets certificates.
    names_changed: Notify,
    sign_ins: Mutex<HashMap<String, SignIn>>,
    signed_in: Mutex<HashMap<String, SignedIn>>,
    /// By the id of the computer.
    links: Mutex<HashMap<String, Link>>,
    /// Codes asked from a computer: whose answer it is, and who waits for it.
    asked: Mutex<HashMap<u64, (String, oneshot::Sender<String>)>>,
    counter: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn random(bytes: usize) -> String {
    let mut made = vec![0u8; bytes];
    getrandom::fill(&mut made).expect("system randomness");
    BASE64_URL_SAFE_NO_PAD.encode(made)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hash(text: &str) -> String {
    hex(&Sha256::digest(text))
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs() as i64)
}

/// What went wrong, for the user of the app.
struct Problem(StatusCode, &'static str);

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<rusqlite::Error> for Problem {
    fn from(error: rusqlite::Error) -> Self {
        eprintln!("store: {error}");
        Problem(StatusCode::INTERNAL_SERVER_ERROR, "The account server has a problem with its storage.")
    }
}

impl Service {
    fn host(&self, label: &str) -> String {
        format!("{label}.{}", self.domain)
    }

    fn address(&self, label: &str) -> String {
        let port = self.url.port().map(|port| format!(":{port}")).unwrap_or_default();
        format!("{}://{}{port}", self.url.scheme(), self.host(label))
    }

    fn google_back(&self) -> String {
        self.url.join("/signin/google").expect("a path").into()
    }

    fn may_sign_in(&self, email: &str) -> bool {
        self.allowed.iter().any(|allowed| allowed.eq_ignore_ascii_case(email))
    }

    fn caller(&self, headers: &HeaderMap) -> Result<Computer, Problem> {
        let token = headers.get(AUTHORIZATION).and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "));
        let found = token.map(|token| self.store.by_token(&hash(token))).transpose()?.flatten();
        found.filter(|computer| self.may_sign_in(&computer.email)).ok_or(Problem(StatusCode::UNAUTHORIZED, "This computer is not signed in."))
    }

    /// The caller, and another computer of its account to do something with. A waiting one may do nothing.
    fn pair(&self, headers: &HeaderMap, id: &str) -> Result<(Computer, Computer), Problem> {
        let caller = self.caller(headers)?;
        if caller.waiting.is_some() {
            return Err(Problem(StatusCode::FORBIDDEN, "This computer has not been let in yet."));
        }
        let other = self.store.of_account(&caller.account)?.into_iter().find(|other| other.id == id);
        Ok((caller, other.ok_or(Problem(StatusCode::NOT_FOUND, "That computer is no longer in the account."))?))
    }

    fn device(&self, computer: &Computer) -> Device {
        let host = self.host(&computer.label);
        let ready = computer.waiting.is_none() && computer.allowed && self.certificates.as_ref().is_none_or(|certificates| certificates.exists(&host));
        Device {
            id: computer.id.clone(),
            environment_id: computer.environment_id.clone(),
            name: computer.name.clone(),
            os: computer.os.clone(),
            online: lock(&self.links).contains_key(&computer.id),
            waiting: computer.waiting.clone(),
            url: ready.then(|| self.address(&computer.label)),
        }
    }

    /// Tells the account's computers how things are now.
    fn tell(&self, account: &str) {
        let computers = match self.store.of_account(account) {
            Ok(computers) => computers,
            Err(error) => return eprintln!("store: {error}"),
        };
        let devices: Vec<Device> = computers.iter().map(|computer| self.device(computer)).collect();
        let links = lock(&self.links);
        for computer in &computers {
            if let Some(link) = links.get(&computer.id) {
                link.handle.send(&ToDevice::State { email: computer.email.clone(), own: computer.id.clone(), devices: seen_by(computer, &devices) });
            }
        }
    }

    fn remove(&self, id: &str) -> rusqlite::Result<()> {
        self.store.remove(id)?;
        lock(&self.links).remove(id);
        Ok(())
    }
}

/// What the computer may know of its account's: a waiting one sees only itself.
fn seen_by(computer: &Computer, devices: &[Device]) -> Vec<Device> {
    devices.iter().filter(|device| computer.waiting.is_none() || device.id == computer.id).cloned().collect()
}

#[derive(Deserialize)]
struct Start {
    challenge: String,
    state: String,
    /// Where Zerux listens on the computer; the phone app has none.
    port: Option<u16>,
}

/// The browser comes here from the app, and goes on to Google.
async fn start_sign_in(State(service): State<Arc<Service>>, Query(start): Query<Start>) -> Response {
    let mark = random(24);
    {
        let mut sign_ins = lock(&service.sign_ins);
        sign_ins.retain(|_, one| one.since.elapsed() < SIGN_IN);
        if sign_ins.len() >= MAX_SIGN_INS || start.challenge.len() != 43 || start.state.len() > 100 {
            return StatusCode::BAD_REQUEST.into_response();
        }
        sign_ins.insert(mark.clone(), SignIn { challenge: start.challenge, state: start.state, port: start.port, since: Instant::now() });
    }
    match service.google.page(&service.google_back(), &mark) {
        Ok(page) => Redirect::to(&page).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[derive(Deserialize)]
struct FromGoogle {
    state: String,
    code: Option<String>,
}

/// Back from Google: on to the Zerux on the device the browser runs on, and no other.
async fn finish_sign_in(State(service): State<Arc<Service>>, Query(answer): Query<FromGoogle>) -> Response {
    let Some(asked) = lock(&service.sign_ins).remove(&answer.state).filter(|one| one.since.elapsed() < SIGN_IN) else {
        return (StatusCode::BAD_REQUEST, "This sign-in took too long. Start again in Zerux.").into_response();
    };
    let result = match answer.code {
        None => ("error", "cancelled".to_owned()),
        Some(code) => match service.google.person(&service.http, &service.google_back(), &code).await {
            Err(error) => {
                eprintln!("google: {error}");
                ("error", "failed".to_owned())
            }
            Ok(person) if !service.may_sign_in(&person.email) => ("error", "not_allowed".to_owned()),
            Ok(person) => {
                let code = random(32);
                let mut signed_in = lock(&service.signed_in);
                signed_in.retain(|_, one| one.since.elapsed() < FETCH);
                signed_in.insert(code.clone(), SignedIn { challenge: asked.challenge, person, since: Instant::now() });
                ("code", code)
            }
        },
    };
    let back = asked.port.map_or("zerux://account".to_owned(), |port| format!("http://127.0.0.1:{port}/api/account/callback"));
    let back = Url::parse_with_params(&back, [("state", asked.state), (result.0, result.1)]);
    Redirect::to(back.expect("an address").as_str()).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fetch {
    code: String,
    verifier: String,
    environment_id: String,
    name: String,
    os: String,
}

/// Gives the computer that asked its token.
async fn token(State(service): State<Arc<Service>>, Json(fetch): Json<Fetch>) -> Result<Response, Problem> {
    let wrong = Problem(StatusCode::UNAUTHORIZED, "This sign-in is no longer valid. Try again.");
    let found = lock(&service.signed_in).remove(&fetch.code).filter(|one| one.since.elapsed() < FETCH);
    let Some(found) = found.filter(|one| one.challenge == BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(&fetch.verifier))) else { return Err(wrong) };
    let short = |text: &str| text.trim().chars().take(80).collect::<String>();
    if fetch.environment_id.is_empty() || fetch.environment_id.len() > 100 {
        return Err(Problem(StatusCode::BAD_REQUEST, "This version of Zerux does not match the account server."));
    }
    let account = found.person.account;
    let mut number = [0u8; 4];
    getrandom::fill(&mut number).expect("system randomness");
    let mut computer = Computer {
        id: random(12),
        // The same for the same Zerux, so that what others keep of it stays right when it signs in again.
        label: hash(&format!("{account}|{}", fetch.environment_id))[..16].to_owned(),
        account,
        email: found.person.email,
        environment_id: fetch.environment_id,
        name: short(&fetch.name),
        os: short(&fetch.os),
        waiting: Some(format!("{:04}", u32::from_be_bytes(number) % 10_000)),
        allowed: false,
    };
    let token = random(32);
    service.store.add(&mut computer, &hash(&token), now())?;
    service.tell(&computer.account);
    Ok(Json(json!({ "token": token })).into_response())
}

async fn tunnel(State(service): State<Arc<Service>>, headers: HeaderMap, socket: WebSocketUpgrade) -> Result<Response, Problem> {
    let computer = service.caller(&headers)?;
    Ok(socket.on_upgrade(move |socket| serve(service, computer, socket)))
}

async fn serve(service: Arc<Service>, computer: Computer, socket: WebSocket) {
    let socket = socket
        .map(|message| {
            message.map(|message| match message {
                Message::Text(text) => Frame::Text(text.to_string()),
                Message::Binary(bytes) => Frame::Data(bytes),
                _ => Frame::Alive,
            })
        })
        .with(|frame: Frame| {
            std::future::ready(Ok::<_, axum::Error>(match frame {
                Frame::Text(text) => Message::Text(text.into()),
                Frame::Data(bytes) => Message::Binary(bytes),
                Frame::Ping | Frame::Alive => Message::Ping(bytes::Bytes::new()),
            }))
        });
    let (handle, mut events) = zerux_tunnel::run(socket, true);
    let (end, mut ended) = oneshot::channel();
    let number = service.counter.fetch_add(1, Ordering::Relaxed);
    // A new tunnel of the same computer takes the place of the old one.
    lock(&service.links).insert(computer.id.clone(), Link { number, handle, _end: end });
    // It may have been removed meanwhile, which found no link to end.
    if !service.store.of_account(&computer.account).is_ok_and(|all| all.iter().any(|one| one.id == computer.id)) {
        lock(&service.links).remove(&computer.id);
        return;
    }
    let _ = service.store.seen(&computer.id, now());
    service.tell(&computer.account);
    loop {
        let event = tokio::select! {
            event = events.recv() => event,
            _ = &mut ended => return,
        };
        let Some(event) = event else { break };
        let Event::Message(text) = event else { continue };
        match serde_json::from_str(&text) {
            Ok(ToService::Reachable { allowed }) => {
                if let Err(error) = service.store.set_allowed(&computer.id, allowed) {
                    eprintln!("store: {error}");
                }
                service.names_changed.notify_one();
                service.tell(&computer.account);
            }
            Ok(ToService::Paired { request, code }) => {
                let mut asked = lock(&service.asked);
                if asked.get(&request).is_some_and(|(whose, _)| *whose == computer.id) {
                    let _ = asked.remove(&request).expect("it is there").1.send(code);
                }
            }
            // From a newer Zerux.
            Err(_) => {}
        }
    }
    let _ = service.store.seen(&computer.id, now());
    let last = {
        let mut links = lock(&service.links);
        let last = links.get(&computer.id).is_some_and(|link| link.number == number);
        if last {
            links.remove(&computer.id);
        }
        last
    };
    if last {
        service.tell(&computer.account);
    }
}

/// For the phone app, which keeps no tunnel: what `ToDevice::State` tells the computers.
async fn computers(State(service): State<Arc<Service>>, headers: HeaderMap) -> Result<Response, Problem> {
    let caller = service.caller(&headers)?;
    service.store.seen(&caller.id, now())?;
    let devices: Vec<Device> = service.store.of_account(&caller.account)?.iter().map(|computer| service.device(computer)).collect();
    Ok(Json(json!({ "email": caller.email, "own": caller.id, "devices": seen_by(&caller, &devices) })).into_response())
}

/// Asks the other computer for a code that lets the caller in.
async fn connect(State(service): State<Arc<Service>>, Path(id): Path<String>, headers: HeaderMap) -> Result<Response, Problem> {
    let (caller, other) = service.pair(&headers, &id)?;
    let Some(url) = service.device(&other).url else { return Err(Problem(StatusCode::CONFLICT, "That computer does not let others use it.")) };
    let request = service.counter.fetch_add(1, Ordering::Relaxed);
    let (reply, answer) = oneshot::channel();
    lock(&service.asked).insert(request, (other.id.clone(), reply));
    if let Some(link) = lock(&service.links).get(&other.id) {
        link.handle.send(&ToDevice::Pair { request, device: caller.id, name: caller.name });
    } else {
        lock(&service.asked).remove(&request);
        return Err(Problem(StatusCode::CONFLICT, "That computer is not online."));
    }
    let code = tokio::time::timeout(ANSWER, answer).await;
    lock(&service.asked).remove(&request);
    let Ok(Ok(code)) = code else { return Err(Problem(StatusCode::BAD_GATEWAY, "That computer did not answer.")) };
    Ok(Json(json!({ "url": url, "code": code })).into_response())
}

async fn approve(State(service): State<Arc<Service>>, Path(id): Path<String>, headers: HeaderMap) -> Result<StatusCode, Problem> {
    let (caller, other) = service.pair(&headers, &id)?;
    if other.waiting.is_some() {
        for old in service.store.approve(&other)? {
            lock(&service.links).remove(&old);
        }
        service.names_changed.notify_one();
        service.tell(&caller.account);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Turns a waiting computer away, or takes one out of the account.
async fn remove(State(service): State<Arc<Service>>, Path(id): Path<String>, headers: HeaderMap) -> Result<StatusCode, Problem> {
    let (caller, other) = service.pair(&headers, &id)?;
    service.remove(&other.id)?;
    service.tell(&caller.account);
    Ok(StatusCode::NO_CONTENT)
}

async fn sign_out(State(service): State<Arc<Service>>, headers: HeaderMap) -> Result<StatusCode, Problem> {
    let caller = service.caller(&headers)?;
    service.remove(&caller.id)?;
    service.tell(&caller.account);
    Ok(StatusCode::NO_CONTENT)
}

/// Shows Let's Encrypt that the name is ours.
async fn challenge(State(service): State<Arc<Service>>, Path(token): Path<String>) -> Response {
    service.certificates.as_ref().and_then(|certificates| certificates.answer(&token)).map_or(StatusCode::NOT_FOUND.into_response(), IntoResponse::into_response)
}

/// Gets and renews certificates, one at a time, and forgets computers long gone.
async fn tend(service: Arc<Service>) {
    loop {
        if let Err(error) = service.store.expire(now() - FORGET_DAYS * 86_400) {
            eprintln!("store: {error}");
        }
        if let Some(certificates) = &service.certificates {
            for label in service.store.labels().unwrap_or_default() {
                if certificates.ensure(&service.host(&label)).await {
                    let accounts = service.store.by_label(&label).ok().flatten();
                    accounts.inspect(|computer| service.tell(&computer.account));
                }
            }
        }
        // A computer that stays connected is in use.
        let online: Vec<String> = lock(&service.links).keys().cloned().collect();
        for id in online {
            let _ = service.store.seen(&id, now());
        }
        let _ = tokio::time::timeout(Duration::from_secs(3600), service.names_changed.notified()).await;
    }
}

/// Serves until the runtime stops. Returns the address it listens on.
pub async fn start(options: Options) -> io::Result<SocketAddr> {
    std::fs::create_dir_all(&options.data_dir)?;
    let store = Store::open(&options.data_dir.join("connect.sqlite")).map_err(io::Error::other)?;
    let domain = options.url.host_str().ok_or_else(|| io::Error::other("the address needs a host name"))?.to_owned();
    let certificates = options.certificates.map(|dir| Certificates::new(dir, &options.data_dir)).transpose()?;
    let listener = tokio::net::TcpListener::bind(options.listen).await?;
    let address = listener.local_addr()?;
    let mut url = options.url;
    if options.listen.port() == 0 {
        // In tests the port is known only now.
        let _ = url.set_port(Some(address.port()));
    }
    let service = Arc::new(Service {
        url,
        domain,
        google: options.google,
        allowed: options.allowed,
        http: reqwest::Client::builder().timeout(Duration::from_secs(15)).build().map_err(io::Error::other)?,
        store,
        certificates,
        names_changed: Notify::new(),
        sign_ins: Mutex::default(),
        signed_in: Mutex::default(),
        links: Mutex::default(),
        asked: Mutex::default(),
        counter: AtomicU64::new(1),
    });
    tokio::spawn(tend(Arc::clone(&service)));
    let app = Router::new()
        .route("/", get(|| async { "This is an account server of Zerux. Enter its address in Zerux, under Settings > Devices." }))
        .route("/signin", get(start_sign_in))
        .route("/signin/google", get(finish_sign_in))
        .route("/api/token", post(token))
        .route("/api/signout", post(sign_out))
        .route("/api/computers", get(computers))
        .route("/api/computers/{id}/connect", post(connect))
        .route("/api/computers/{id}/approve", post(approve))
        .route("/api/computers/{id}/remove", post(remove))
        .route("/tunnel", get(tunnel))
        .route("/.well-known/acme-challenge/{token}", get(challenge))
        .layer(axum::middleware::from_fn_with_state(Arc::clone(&service), proxy::other_names))
        .with_state(service);
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            eprintln!("stopped: {error}");
        }
    });
    Ok(address)
}

/// Takes all computers of a Google account out, for when none is left to let a new one in.
pub fn forget(data_dir: &std::path::Path, email: &str) -> rusqlite::Result<usize> {
    Store::open(&data_dir.join("connect.sqlite"))?.forget(email)
}
