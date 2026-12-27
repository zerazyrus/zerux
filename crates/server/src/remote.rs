//! Reaching this server from the user's other devices, through Tailscale.
//!
//! The server keeps listening on loopback alone. `tailscale serve` takes HTTPS on the computer's
//! name in the user's own network, with a certificate for it, and passes requests on.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::agent::{find_program, login_path};
use crate::auth::{Auth, Route};
use crate::process::background;

/// The HTTPS ports to serve on, the first that is free.
const PORTS: [u16; 3] = [443, 8443, 10000];
const TIMEOUT: Duration = Duration::from_secs(20);

pub struct Remote {
    auth: Arc<Auth>,
    /// Holds the HTTPS port in use while access is on, so that a restart turns it on again.
    file: PathBuf,
    on: Mutex<Option<On>>,
    /// Stands in for the `tailscale` program, in tests.
    program: Option<PathBuf>,
}

#[derive(Clone)]
struct On {
    host: String,
    port: u16,
}

/// This computer as Tailscale sees it.
struct Node {
    host: String,
}

fn node(status: &Value) -> Result<Node, String> {
    if status["BackendState"] != "Running" {
        return Err("Tailscale is not connected. Open Tailscale, sign in and turn it on, then try again.".into());
    }
    let host = status["Self"]["DNSName"].as_str().unwrap_or_default().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return Err("This computer has no name in your Tailscale network. Turn on MagicDNS at https://login.tailscale.com/admin/dns, then try again.".into());
    }
    // An older Tailscale sends no list of what the network allows.
    if status["Self"]["CapMap"].as_object().is_some_and(|allowed| !allowed.contains_key("https")) {
        return Err("Your Tailscale network has HTTPS turned off. Turn on HTTPS Certificates at https://login.tailscale.com/admin/dns, then try again.".into());
    }
    Ok(Node { host })
}

/// The HTTPS port to take: `last` or a free one. Never one open to the whole internet (Funnel),
/// nor one the user serves something else on.
fn free_port(served: &Value, last: Option<u16>) -> Option<u16> {
    let holds = |port: u16| {
        let ends = format!(":{port}");
        let web = served["Web"].as_object().is_some_and(|sites| sites.keys().any(|site| site.ends_with(&ends)));
        web || !served["TCP"][port.to_string()].is_null()
    };
    let is_public = |port: u16| {
        let ends = format!(":{port}");
        served["AllowFunnel"].as_object().is_some_and(|sites| sites.iter().any(|(site, open)| site.ends_with(&ends) && *open == true))
    };
    last.filter(|port| !is_public(*port)).or_else(|| PORTS.into_iter().find(|port| !holds(*port) && !is_public(*port)))
}

impl Remote {
    pub fn new(auth: Arc<Auth>, data_dir: &std::path::Path, program: Option<PathBuf>) -> Self {
        Remote { auth, file: data_dir.join("remote-port"), on: Mutex::default(), program }
    }

    async fn find(&self) -> Option<PathBuf> {
        if self.program.is_some() {
            return self.program.clone();
        }
        let path: Option<OsString> = login_path().await;
        let app = if cfg!(target_os = "macos") {
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale"
        } else {
            r"C:\Program Files\Tailscale\tailscale.exe"
        };
        find_program(path.as_ref(), "tailscale").or_else(|| Some(PathBuf::from(app)).filter(|app| app.is_file()))
    }

    async fn run(&self, args: &[&str]) -> Result<String, String> {
        let program = self.find().await.ok_or("Tailscale is not installed on this computer. Get it at https://tailscale.com/download, sign in, then try again.")?;
        // The Mac app is its own command line tool when told so.
        let output = background(program).args(args).env("TAILSCALE_BE_CLI", "1").stdin(Stdio::null()).kill_on_drop(true).output();
        let output = match tokio::time::timeout(TIMEOUT, output).await {
            Ok(Ok(output)) => output,
            Ok(Err(error)) => return Err(format!("Tailscale could not be started: {error}")),
            Err(_) => return Err("Tailscale did not answer. Check that it is running, then try again.".into()),
        };
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if said.is_empty() { format!("Tailscale ended with {}.", output.status) } else { said })
    }

    async fn read(&self, args: &[&str]) -> Result<Value, String> {
        let text = self.run(args).await?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|_| "Tailscale gave an answer Zerux cannot read.".to_owned())
    }

    fn remembered(&self) -> Option<u16> {
        std::fs::read_to_string(&self.file).ok()?.trim().parse().ok()
    }

    /// As the UI's `DesktopServerExposureState`.
    fn describe(on: Option<&On>) -> Value {
        let address = on.map(|on| if on.port == 443 { format!("https://{}", on.host) } else { format!("https://{}:{}", on.host, on.port) });
        json!({
            "mode": if on.is_some() { "network-accessible" } else { "local-only" },
            "endpointUrl": address,
            "advertisedHost": on.map(|on| &on.host),
            "tailscaleServeEnabled": on.is_some(),
            "tailscaleServePort": on.map_or(PORTS[0], |on| on.port),
        })
    }

    pub async fn state(&self) -> Value {
        Self::describe(self.on.lock().await.as_ref())
    }

    /// Turns access on or off, and answers with the state after it.
    pub async fn set(&self, enabled: bool) -> Result<Value, String> {
        let mut on = self.on.lock().await;
        if enabled {
            *on = Some(self.turn_on().await?);
        } else {
            // Refused from here on, whatever Tailscale answers.
            self.auth.set_remote_host(Route::Tailscale, None);
            *on = None;
            if let Some(port) = self.remembered() {
                self.run(&["serve", &format!("--https={port}"), "--set-path=/", "off"]).await?;
                std::fs::remove_file(&self.file).map_err(|error| error.to_string())?;
            }
        }
        Ok(Self::describe(on.as_ref()))
    }

    async fn turn_on(&self) -> Result<On, String> {
        let node = node(&self.read(&["status", "--json"]).await?)?;
        let served = self.read(&["serve", "status", "--json"]).await?;
        let port = free_port(&served, self.remembered()).ok_or("Ports 443, 8443 and 10000 are all in use by Tailscale Serve on this computer.")?;
        // Written first: a port served but not remembered could not be turned off.
        std::fs::write(&self.file, port.to_string()).map_err(|error: io::Error| error.to_string())?;
        let target = format!("http://127.0.0.1:{}", self.auth.port());
        self.run(&["serve", "--bg", &format!("--https={port}"), &target]).await?;
        self.auth.set_remote_host(Route::Tailscale, Some(node.host.clone()));
        Ok(On { host: node.host, port })
    }

    /// Turns access on again after a restart. Tailscale may start later than Zerux.
    pub async fn resume(self: Arc<Self>) {
        for wait in [0, 5, 15, 30, 60, 120, 300] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            let mut on = self.on.lock().await;
            if on.is_some() || self.remembered().is_none() {
                return;
            }
            match self.turn_on().await {
                Ok(now) => {
                    *on = Some(now);
                    return;
                }
                Err(error) => eprintln!("[remote] {error}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_of_the_user_or_of_the_internet_is_left_alone() {
        assert_eq!(free_port(&Value::Null, None), Some(443));
        let served = json!({ "TCP": { "443": { "HTTPS": true } }, "Web": { "mac.tail.ts.net:443": { "Handlers": { "/": { "Proxy": "http://127.0.0.1:3000" } } } } });
        assert_eq!(free_port(&served, None), Some(8443));
        // Its own port from the last run.
        assert_eq!(free_port(&served, Some(443)), Some(443));
        let public = json!({ "TCP": { "443": { "HTTPS": true } }, "AllowFunnel": { "mac.tail.ts.net:443": true } });
        assert_eq!(free_port(&public, Some(443)), Some(8443));
    }

    #[test]
    fn says_what_tailscale_still_needs() {
        let ready = json!({ "BackendState": "Running", "Self": { "DNSName": "Mac.tail.ts.net.", "CapMap": { "https": null } } });
        assert_eq!(node(&ready).ok().unwrap().host, "mac.tail.ts.net");
        let mut off = ready.clone();
        off["BackendState"] = json!("Stopped");
        assert!(node(&off).err().unwrap().contains("not connected"));
        let mut plain = ready;
        plain["Self"]["CapMap"] = json!({ "ssh": null });
        assert!(node(&plain).err().unwrap().contains("HTTPS"));
    }
}
