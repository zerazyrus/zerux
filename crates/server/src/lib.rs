//! Zerux's local server. It serves the web UI and speaks the protocol that UI was built
//! against: HTTP auth and environment endpoints, and Effect RPC as JSON over the `/ws`
//! WebSocket. Only loopback connections are accepted.

mod account;
mod auth;
mod background_settings;
mod agent;
mod agent_sessions;
mod app_tools;
mod assets;
mod attachments;
mod child_work;
mod clones;
mod managed_folders;
mod project_file;
mod thread_workspace;
mod tools;
mod workspace_folders;
mod task_folders;
mod worktree_setup;
mod acp;
pub mod acp_mcp_call;
mod claude;
mod codex;
mod connections;
mod command_output;
pub mod daily;
mod defaults;
mod diagnostics;
mod echo;
mod editors;
mod environment;
mod files;
mod force_stop;
mod goal;
mod handoff;
mod instances;
mod keep_awake;
mod keybindings;
mod keyring;
mod limit_recovery;
mod live;
mod mcp_apps;
mod local_servers;
mod methods;
mod orchestration;
mod os;
mod paths;
mod preparation;
mod own_server;
mod preview;
mod preview_themes;
mod process;
mod projects;
mod providers;
mod queue;
mod remote;
mod restart;
mod streaming;
mod suggestions;
mod rewind;
mod rpc;
mod scheduled;
mod search;
mod secret_requests;
mod secrets;
mod settings;
mod settings_ops;
mod sign_in;
mod settlement;
mod speech;
mod storage;
mod store;
mod subagents;
mod terminal;
mod text;
mod thread_changes;
mod thread_find;
mod thread_lookup;
mod thread_search;
mod threads;
mod usage;
mod usage_limits;
mod vcs;
mod workspace;

use std::io;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, State as Extract};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde_json::json;
use tower_http::services::{ServeDir, ServeFile};

pub use account::Account;
pub use agent::login_path;
pub use app_tools::Shell;
pub use app_tools::browser::{Answer, Browser, Ran};
pub use auth::Auth;
pub use connections::Connections;
pub use environment::Environment;
pub use own_server::OwnServer;
pub use remote::Remote;
pub use zerux_speech::run_if_asked as run_speech_worker_if_asked;

pub struct Options {
    /// The built web UI (`index.html` and `assets/`).
    pub ui_dir: PathBuf,
    /// Where the server keeps its state.
    pub data_dir: PathBuf,
    /// The folder agents work in when no project is chosen.
    pub cwd: PathBuf,
    /// Looked in for `gh` and `glab` before the user's `PATH`.
    pub tools_dir: Option<PathBuf>,
    /// Serves the agents' release files in place of the vendors' sites: `<url>/<host>/<path>`.
    pub downloads_url: Option<String>,
    /// Offers Echo, the stand-in agent, to try the UI and for tests.
    pub echo: bool,
    /// Stands in for the `tailscale` program, in tests.
    pub tailscale: Option<PathBuf>,
    /// The same for `ssh`.
    pub ssh: Option<PathBuf>,
    /// The same for the speech worker, which is this program itself otherwise (see [`zerux_speech::run_if_asked`]).
    pub speech_worker: Option<PathBuf>,
}

pub struct Server {
    pub port: u16,
    pub auth: Arc<Auth>,
    /// Lets the user's other devices in.
    pub remote: Arc<Remote>,
    pub own_server: Arc<OwnServer>,
    /// The user's account, whose computers use each other.
    pub account: Arc<Account>,
    /// The other computers whose Zerux the window uses.
    pub connections: Connections,
    /// Takes the desktop shell's browser, which gives the agents its tools.
    pub browser: Shell,
}

impl Server {
    /// A one-time URL that signs the opening browser in and lands on the app.
    pub fn pairing_url(&self) -> String {
        format!("http://127.0.0.1:{}/pair#token={}", self.port, self.auth.mint_pairing_token())
    }
}

pub(crate) struct State {
    pub options: Options,
    pub auth: Arc<Auth>,
    pub account: Arc<Account>,
    pub environment: Environment,
    pub projects: projects::Projects,
    pub settings: settings::Settings,
    pub keybindings: keybindings::Keybindings,
    pub threads: threads::Threads,
    pub codex: codex::Codex,
    pub claude: claude::Claude,
    pub acp: acp::Acp,
    pub providers: providers::Providers,
    pub generators: text::generators::Cache,
    pub terminals: Arc<terminal::Terminals>,
    pub vcs: vcs::Vcs,
    pub scheduled: scheduled::Scheduled,
    pub secret_requests: secret_requests::SecretRequests,
    pub diagnostics: diagnostics::Diagnostics,
    pub storage: storage::Storage,
    pub usage: usage::Usage,
    pub daily: daily::Daily,
    pub suggestions: suggestions::Suggestions,
    pub previews: preview::Previews,
    pub app_tools: app_tools::AppTools,
    pub local_servers: local_servers::LocalServers,
    pub assets: assets::Assets,
    pub preview_themes: preview_themes::PreviewThemes,
    pub clones: clones::Clones,
    pub setups: worktree_setup::Setups,
    pub speech: speech::Speech,
    pub cloud_speech: speech::Cloud,
    pub voices: speech::Voices,
    pub readings: speech::Readings,
    /// Sign-ins to OpenRouter under way.
    pub sign_ins: speech::SignIns,
    /// One move of a thread to another workspace at a time.
    pub moves: tokio::sync::Mutex<()>,
}

/// Binds a loopback port and serves until the runtime stops.
pub async fn start(options: Options) -> io::Result<Server> {
    os::create_private_dir(&options.data_dir)?;
    let listener = bind(&options.data_dir.join("port")).await?;
    let port = listener.local_addr()?.port();
    let environment = Environment::load(&options.data_dir)?;
    let connections = Connections::new(&options.data_dir, &environment.id);
    let store = store::Store::open(&options.data_dir.join("zerux.sqlite")).map_err(io::Error::other)?;
    let auth = Arc::new(Auth::load(port, &store).map_err(io::Error::other)?);
    let remote = Arc::new(Remote::new(Arc::clone(&auth), &options.data_dir, options.tailscale.clone()));
    let own_server = Arc::new(OwnServer::new(Arc::clone(&auth), &options.data_dir, options.ssh.clone()));
    let account = Arc::new(Account::new(Arc::clone(&auth), &options.data_dir, &environment.id, &environment.label));
    let projects = projects::Projects::new(store);
    let settings = settings::Settings::load(options.data_dir.join("settings.json"), options.echo);
    let keybindings = keybindings::Keybindings::new(options.data_dir.join("keybindings.json"));
    let (threads, pending) = threads::Threads::new();
    let terminals = terminal::Terminals::new(&options.data_dir);
    let secret_requests = secret_requests::SecretRequests::new(&options.data_dir);
    secret_requests.sweep();
    let app_tools = app_tools::AppTools::new(port)?;
    let browser = Arc::clone(&app_tools.shell);
    let daily = daily::Daily::new(&options.data_dir)?;
    let speech = speech::Speech::new(&options.data_dir, options.downloads_url.clone());
    let voices = speech::Voices::new(&options.data_dir);
    let state = Arc::new(State { speech, voices, readings: speech::Readings::default(), cloud_speech: speech::Cloud::default(), sign_ins: speech::SignIns::default(), app_tools, options, auth: Arc::clone(&auth), account: Arc::clone(&account), environment, projects, settings, keybindings, threads, codex: codex::Codex::new(), claude: claude::Claude::new(), acp: acp::Acp::default(), providers: providers::Providers::new(), generators: text::generators::Cache::default(), terminals, vcs: vcs::Vcs::default(), suggestions: suggestions::Suggestions::new(),
        previews: preview::Previews::new(), local_servers: local_servers::LocalServers::default(), assets: assets::Assets::new(), preview_themes: preview_themes::PreviewThemes::default(), clones: clones::Clones::default(), setups: worktree_setup::Setups::default(), moves: tokio::sync::Mutex::default(), scheduled: scheduled::Scheduled::new(), secret_requests, diagnostics: diagnostics::Diagnostics::new().map_err(io::Error::other)?, storage: storage::Storage::new(), usage: usage::Usage::default(), daily });
    state.daily.start(&state);
    tokio::spawn(vcs::checkpoints::serve(Arc::clone(&state), pending.snapshots));
    tokio::spawn(queue::serve(Arc::clone(&state), pending.ended));
    let changes = state.threads.changes.subscribe();
    let cut_short = restart::find(&state).map_err(io::Error::other)?;
    state.threads.recover(&state, &cut_short).await.map_err(io::Error::other)?;
    subagents::recover(&state).await.map_err(io::Error::other)?;
    text::titles::recover(&state).await.map_err(io::Error::other)?;
    scheduled::start(&state).map_err(io::Error::other)?;
    tokio::spawn(orchestration::finish_deletions(Arc::clone(&state)));
    tokio::spawn(diagnostics::serve(Arc::clone(&state)));
    tokio::spawn(settlement::serve(Arc::clone(&state)));
    tokio::spawn(limit_recovery::serve(Arc::clone(&state)));
    tokio::spawn(storage::serve(Arc::clone(&state)));
    tokio::spawn(providers::background::serve(Arc::clone(&state)));
    tokio::spawn(providers::auto_update::serve(Arc::clone(&state)));
    tokio::spawn(keep_awake::serve(Arc::clone(&state)));
    tokio::spawn(speech::serve(Arc::clone(&state)));
    let going_on = Arc::clone(&state);
    tokio::spawn(async move {
        // A delegated task that goes on has not ended.
        restart::go_on(Arc::clone(&going_on), cut_short).await;
        app_tools::delegate::serve(going_on, changes).await;
    });
    account.start(&state);
    let app = router(state);
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            eprintln!("[server] stopped: {error}");
        }
    });
    tokio::spawn(Arc::clone(&remote).resume());
    own_server.start();
    Ok(Server { port, auth, remote, own_server, account, connections, browser })
}

/// Reuses the port of the last run when it is free, else takes a new one and remembers it.
/// The UI keeps its state (drafts, layout, settings) in web storage, which belongs to the
/// origin, and the origin includes the port.
async fn bind(remembered: &Path) -> io::Result<tokio::net::TcpListener> {
    let last = std::fs::read_to_string(remembered).ok().and_then(|text| text.trim().parse::<u16>().ok());
    if let Some(port) = last {
        if let Ok(listener) = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
            return Ok(listener);
        }
    }
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    std::fs::write(remembered, listener.local_addr()?.port().to_string())?;
    Ok(listener)
}

/// The shell snapshot over HTTP, which the UI asks for before its socket is up.
async fn shell(Extract(state): Extract<Arc<State>>, headers: HeaderMap) -> Response {
    if state.auth.session(&headers).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match methods::shell_snapshot(&state) {
        Ok((snapshot, _)) => Json(snapshot).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": error.to_string() }))).into_response(),
    }
}

/// Without this a browser may show the page from its memory after an update, or while the computer is away.
async fn check_page(mut response: Response) -> Response {
    let headers = response.headers_mut();
    if headers.get(header::CONTENT_TYPE).is_some_and(|kind| kind.as_bytes().starts_with(b"text/html")) {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    response
}

fn router(state: Arc<State>) -> Router {
    let index = state.options.ui_dir.join("index.html");
    let ui = ServeDir::new(&state.options.ui_dir).fallback(ServeFile::new(index));
    let ui = Router::new().fallback_service(ui).layer(axum::middleware::map_response(check_page));
    Router::new()
        .route("/api/auth/session", get(auth::session))
        .route("/api/auth/browser-session", post(auth::browser_session))
        .route("/oauth/token", post(auth::token))
        .route("/api/auth/websocket-ticket/{purpose}", post(auth::ticket))
        .route("/api/auth/pairing-token", post(auth::create_pairing))
        .route("/api/auth/pairing-links/revoke", post(auth::revoke_pairing))
        .route("/api/auth/connect-devices/approve", post(auth::approve))
        .route("/api/auth/connect-devices/revoke", post(auth::revoke_device))
        .route("/api/auth/clients/revoke", post(auth::revoke_client))
        .route("/api/auth/clients/revoke-others", post(auth::revoke_others))
        .route("/api/account/callback", get(account::callback))
        .route("/.well-known/zerux/environment", get(environment::descriptor))
        .route("/api/orchestration/shell", get(shell))
        .route("/api/hooks/{task}/{token}", any(scheduled::receive))
        .route("/mcp", post(app_tools::post))
        .route("/api/attachments/upload/{token}", post(attachments::upload::post).layer(DefaultBodyLimit::disable()))
        .route("/api/assets/{token}/{*name}", get(assets::serve::get))
        .merge(speech::routes::router(&state))
        // Anything else under /api is an endpoint this server lacks, not a page of the UI.
        .route("/api/{*rest}", any(|| async { (StatusCode::NOT_FOUND, Json(json!({ "error": "not found" }))) }))
        .route("/ws", get(rpc::upgrade))
        .route("/ws/voice", get(speech::upgrade))
        .fallback_service(ui)
        .layer(axum::middleware::from_fn_with_state(Arc::clone(&state), auth::guard))
        .with_state(state)
}
