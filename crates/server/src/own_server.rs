//! Reaching this server through a server of the user's own.
//!
//! The system's `ssh` keeps a tunnel open from there to this server on loopback. On that side it
//! ends in a socket only the web server may open, which takes HTTPS for the domain and passes
//! requests on. `docs/own-server.md` tells how to set that up.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_util::sync::CancellationToken;

use crate::agent::{find_program, login_path};
use crate::auth::{Auth, Route};
use crate::process::{Group, Signal, background, spawn_group};

/// How long to wait before each new try; the last one repeats.
pub(crate) const WAITS: [u64; 6] = [1, 2, 5, 10, 30, 60];
const TICK: Duration = Duration::from_secs(5);

#[derive(Clone, Default, Deserialize, Serialize)]
struct Config {
    enabled: bool,
    /// The name other devices open.
    domain: String,
    /// `user@host` or `user@host:port`, for ssh.
    address: String,
}

#[derive(Clone, PartialEq)]
enum Status {
    Off,
    Connecting,
    Connected,
}

struct Inner {
    config: Config,
    status: Status,
    /// Why the last try failed.
    problem: Option<String>,
    running: Option<CancellationToken>,
}

pub struct OwnServer {
    auth: Arc<Auth>,
    file: PathBuf,
    key: PathBuf,
    known_hosts: PathBuf,
    inner: Mutex<Inner>,
    /// Held while the key is made, which both the page and the tunnel may ask for.
    making_key: tokio::sync::Mutex<()>,
    /// Stands in for the `ssh` program, in tests.
    program: Option<PathBuf>,
}

struct Target<'a> {
    login: &'a str,
    port: u16,
}

fn is_name(text: &str) -> bool {
    !text.is_empty() && !text.starts_with(['-', '.']) && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
}

fn target(address: &str) -> Option<Target<'_>> {
    let (login, port) = match address.rsplit_once(':') {
        Some((login, port)) => (login, port.parse().ok().filter(|port| *port > 0)?),
        None => (address, 22),
    };
    let (user, host) = login.split_once('@')?;
    (is_name(user) && is_name(host)).then_some(Target { login, port })
}

/// What ssh's last words mean for the user.
fn explain(said: &str, known_hosts: &Path) -> String {
    let has = |part: &str| said.contains(part);
    if has("Permission denied") {
        "The server does not accept this computer's key. Add the key below to it, as the guide tells.".into()
    } else if has("Host key verification failed") || has("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        format!("The server is not the one Zerux connected to before. If you installed it anew, delete {} and turn access on again.", known_hosts.display())
    } else if has("remote port forwarding failed") {
        "The server refused to open the tunnel. Check its setup against the guide.".into()
    } else if said.is_empty() {
        "The connection to the server was lost.".into()
    } else {
        said.to_owned()
    }
}

/// A running ssh, which ends with this value and with Zerux itself.
struct Tunnel {
    child: tokio::process::Child,
    group: Group,
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.group.signal(Signal::Terminate);
    }
}

impl OwnServer {
    pub fn new(auth: Arc<Auth>, data_dir: &Path, program: Option<PathBuf>) -> Self {
        let file = data_dir.join("own-server.json");
        let config = std::fs::read(&file).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
        let inner = Mutex::new(Inner { config, status: Status::Off, problem: None, running: None });
        OwnServer { auth, file, key: data_dir.join("own-server-key"), known_hosts: data_dir.join("own-server-known-hosts"), inner, making_key: tokio::sync::Mutex::default(), program }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// This computer's public key for the server, made when first asked for.
    async fn public_key(&self) -> Result<String, String> {
        let public = self.key.with_extension("pub");
        let _alone = self.making_key.lock().await;
        if !public.is_file() {
            let keygen = find_program(login_path().await.as_ref(), "ssh-keygen").ok_or("OpenSSH is not installed on this computer.")?;
            let mut command = background(keygen);
            command.args(["-q", "-t", "ed25519", "-N", "", "-C", "zerux", "-f"]).arg(&self.key).stdin(Stdio::null());
            let made = command.output().await.map_err(|error| error.to_string())?;
            if !made.status.success() {
                return Err(String::from_utf8_lossy(&made.stderr).trim().to_owned());
            }
        }
        std::fs::read_to_string(public).map(|key| key.trim().to_owned()).map_err(|error| error.to_string())
    }

    /// As the UI's `DesktopOwnServerState`.
    pub async fn state(&self) -> Result<Value, String> {
        let key = self.public_key().await?;
        let inner = self.lock();
        Ok(json!({
            "enabled": inner.config.enabled,
            "domain": inner.config.domain,
            "address": inner.config.address,
            "status": match inner.status { Status::Off => "off", Status::Connecting => "connecting", Status::Connected => "connected" },
            "problem": inner.problem,
            "publicKey": key,
        }))
    }

    pub async fn set(self: &Arc<Self>, enabled: bool, domain: &str, address: &str) -> Result<Value, String> {
        let domain = domain.trim().trim_start_matches("https://").trim_end_matches('/').to_ascii_lowercase();
        let address = address.trim().to_owned();
        if enabled && !(is_name(&domain) && domain.contains('.')) {
            return Err("Enter the domain other devices open, like zerux.example.com.".into());
        }
        if enabled && target(&address).is_none() {
            return Err("Enter the server as user@host, or user@host:port.".into());
        }
        let config = Config { enabled, domain, address };
        std::fs::write(&self.file, serde_json::to_vec(&config).map_err(|error| error.to_string())?).map_err(|error| error.to_string())?;
        self.stop();
        self.lock().config = config;
        self.start();
        self.state().await
    }

    fn stop(&self) {
        self.auth.set_remote_host(Route::OwnServer, None);
        let mut inner = self.lock();
        if let Some(running) = inner.running.take() {
            running.cancel();
        }
        (inner.status, inner.problem) = (Status::Off, None);
    }

    /// Opens the tunnel if the user has it on.
    pub fn start(self: &Arc<Self>) {
        let mut inner = self.lock();
        if !inner.config.enabled {
            return;
        }
        let stop = CancellationToken::new();
        inner.running = Some(stop.clone());
        inner.status = Status::Connecting;
        let config = inner.config.clone();
        drop(inner);
        self.auth.set_remote_host(Route::OwnServer, Some(config.domain.clone()));
        let this = Arc::clone(self);
        tokio::spawn(async move {
            tokio::select! {
                () = stop.cancelled() => {}
                () = this.keep_open(&config, &stop) => {}
            }
        });
    }

    /// Notes how the tunnel is, unless it was stopped meanwhile.
    fn note(&self, stop: &CancellationToken, status: Status, problem: Option<String>) {
        let mut inner = self.lock();
        if !stop.is_cancelled() {
            (inner.status, inner.problem) = (status, problem);
        }
    }

    async fn keep_open(&self, config: &Config, stop: &CancellationToken) {
        let mut tries = 0;
        loop {
            let problem = match self.open(config).await {
                Err(problem) => problem,
                Ok(mut tunnel) => {
                    let said = self.follow(&mut tunnel, stop, &mut tries).await;
                    explain(&said, &self.known_hosts)
                }
            };
            self.note(stop, Status::Connecting, Some(problem));
            sleep_awake(Duration::from_secs(WAITS[tries.min(WAITS.len() - 1)])).await;
            tries += 1;
        }
    }

    async fn open(&self, config: &Config) -> Result<Tunnel, String> {
        let to = target(&config.address).ok_or("Enter the server as user@host, or user@host:port.")?;
        self.public_key().await?;
        let ssh = match &self.program {
            Some(program) => program.clone(),
            None => find_program(login_path().await.as_ref(), "ssh").ok_or("OpenSSH is not installed on this computer.")?,
        };
        let mut command = tied_to_us(&ssh);
        // `-v` is how ssh tells that the tunnel is open.
        command.args(["-v", "-N", "-T", "-F", "none", "-p", &to.port.to_string(), "-i"]).arg(&self.key);
        for option in ["BatchMode=yes", "IdentitiesOnly=yes", "ExitOnForwardFailure=yes", "ServerAliveInterval=10", "ServerAliveCountMax=3", "ConnectTimeout=15", "StrictHostKeyChecking=accept-new"] {
            command.args(["-o", option]);
        }
        // Quoted, as ssh splits the value at spaces.
        command.args(["-o", &format!("UserKnownHostsFile=\"{}\"", self.known_hosts.display().to_string().replace('\\', "/"))]);
        command.args(["-R", &format!("/run/zerux/{}.sock:127.0.0.1:{}", config.domain, self.auth.port()), to.login]);
        command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
        let (child, group) = spawn_group(&mut command).map_err(|error| format!("ssh could not be started: {error}"))?;
        #[cfg(windows)]
        group.end_with_us().map_err(|error| error.to_string())?;
        Ok(Tunnel { child, group })
    }

    /// Waits until the tunnel ends, and returns what ssh said about it last.
    async fn follow(&self, tunnel: &mut Tunnel, stop: &CancellationToken, tries: &mut usize) -> String {
        let Some(stderr) = tunnel.child.stderr.take() else { return String::new() };
        let mut lines = BufReader::new(stderr).lines();
        let mut said = String::new();
        loop {
            tokio::select! {
                line = lines.next_line() => match line {
                    Ok(Some(line)) if line.starts_with("debug1: remote forward success") => {
                        *tries = 0;
                        said.clear();
                        self.note(stop, Status::Connected, None);
                    }
                    Ok(Some(line)) if line.starts_with("debug1:") || line.trim().is_empty() || line.starts_with("Warning: Permanently added") => {}
                    // The last words of a refused key or tunnel must survive ssh's goodbye.
                    Ok(Some(line)) if explain(&said, &self.known_hosts) != said && !said.is_empty() => drop(line),
                    Ok(Some(line)) => said = line,
                    _ => return said,
                },
                // After sleep the connection is gone, and ssh would take half a minute to notice.
                () = slept() => return String::new(),
            }
        }
    }
}

/// ssh, set up to end when Zerux does, however that happens. On Windows its job does that.
fn tied_to_us(ssh: &Path) -> tokio::process::Command {
    if cfg!(windows) {
        return background(ssh);
    }
    let mut command = background("/bin/sh");
    // Our end of its input closes with Zerux.
    command.args(["-c", r#"exec 3<&0; "$@" </dev/null 3<&- & ssh=$!; { read -r _ <&3; kill $ssh; } 2>/dev/null & wait $ssh"#, "sh"]).arg(ssh);
    command
}

/// Returns once the computer has slept.
pub(crate) async fn slept() {
    loop {
        let before = SystemTime::now();
        tokio::time::sleep(TICK).await;
        if before.elapsed().is_ok_and(|passed| passed > TICK * 3) {
            return;
        }
    }
}

/// Waits, but no longer than until the computer wakes.
pub(crate) async fn sleep_awake(time: Duration) {
    tokio::select! {
        () = tokio::time::sleep(time) => {}
        () = slept() => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_cannot_carry_an_option_for_ssh() {
        let read = |address| target(address).map(|to| (to.login.to_owned(), to.port));
        assert_eq!(read("zerux@example.com"), Some(("zerux@example.com".into(), 22)));
        assert_eq!(read("zerux@10.0.0.1:2222"), Some(("zerux@10.0.0.1".into(), 2222)));
        for bad in ["example.com", "-oProxyCommand=x@h", "a@-oProxyCommand=x", "a b@h", "a@h:0", "a@h:x", "@h", "a@"] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }
}
