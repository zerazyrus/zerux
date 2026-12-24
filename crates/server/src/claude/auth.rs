//! Signing Claude in and out: `claude auth login` runs the sign-in and keeps owning its
//! credentials. Its link is caught through `BROWSER` (a script that writes it to a file), and on
//! Windows, where the CLI opens the browser itself, read from what it prints; the browser either returns to the CLI's localhost page by itself, or the user pastes the code from
//! claude.ai, which goes to the CLI's stdin.

#[cfg(unix)]
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

use super::Instance;
use crate::sign_in::{Answer, Flows, until_cancelled};
use crate::{State, instances};

/// How long the CLI gets to hand out its link.
const LINK_WAIT: Duration = Duration::from_secs(30);

pub fn flows(instance: &str) -> Flows {
    Flows::new(
        instance,
        json!([
            { "id": "claudeai", "name": "Claude account", "description": "Pro, Max, Team or Enterprise", "type": "agent" },
            { "id": "console", "name": "Anthropic Console", "description": "API usage billing", "type": "agent" },
        ]),
    )
}

/// Starts a sign-in with `method_id`, ending any flow still going.
pub fn start(state: &Arc<State>, instance: &str, method_id: &str) -> Value {
    let claude = state.claude.instance(instance);
    let (flow_id, cancelled, wire) = claude.auth.begin();
    let state = Arc::clone(state);
    let console = method_id == "console";
    tokio::spawn(async move {
        let flows = &claude.auth;
        match login(&state, &claude, &flow_id, console, cancelled).await {
            Ok(true) => {
                flows.verifying(&flow_id);
                let entry = state.claude.refresh(&state, &claude.id).await;
                flows.end(
                    &flow_id,
                    if entry["auth"]["status"] == "authenticated" { Ok("Signed in to Claude.".to_owned()) } else { Err("Claude did not report a signed-in account. Start again.".to_owned()) },
                );
            }
            Ok(false) => {}
            Err(message) => flows.end(&flow_id, Err(message)),
        }
    });
    wire
}

pub async fn logout(state: &Arc<State>, instance: &str) -> Result<Value, Value> {
    let claude = state.claude.instance(instance);
    let flows = &claude.auth;
    let mut command = instances::program(state, instance).await.map_err(|detail| flows.error("logout", &detail))?.command();
    command.args(["auth", "logout"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let ok = tokio::time::timeout(Duration::from_secs(30), command.status()).await.is_ok_and(|status| status.is_ok_and(|s| s.success()));
    if !ok {
        return Err(flows.error("logout", "Claude could not sign out. Try again."));
    }
    state.claude.refresh(state, instance).await;
    Ok(flows.signed_out("Signed out of Claude."))
}

/// A folder of its own for one sign-in: the `BROWSER` script and the link it writes.
#[cfg(unix)]
struct Scratch(PathBuf);

#[cfg(unix)]
impl Scratch {
    fn new(flow_id: &str) -> std::io::Result<Scratch> {
        let dir = std::env::temp_dir().join(format!("zerux-claude-login-{flow_id}"));
        std::fs::create_dir_all(&dir)?;
        let script = dir.join("browser.sh");
        std::fs::write(&script, "#!/bin/sh\nprintf '%s' \"$1\" > \"$(dirname \"$0\")/link.tmp\" && mv \"$(dirname \"$0\")/link.tmp\" \"$(dirname \"$0\")/link\"\n")?;
        crate::os::make_executable(&script)?;
        Ok(Scratch(dir))
    }

    fn script(&self) -> PathBuf {
        self.0.join("browser.sh")
    }

    fn link(&self) -> Option<String> {
        std::fs::read_to_string(self.0.join("link")).ok().map(|text| text.trim().to_owned()).filter(|text| !text.is_empty())
    }
}

#[cfg(unix)]
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn is_sign_in_link(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

#[cfg(windows)]
struct Scratch;

/// Waits for the link the CLI hands out.
async fn link(scratch: &Scratch, child: &mut tokio::process::Child) -> Result<String, String> {
    #[cfg(windows)]
    let found = async {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let Scratch = scratch;
        let mut lines = BufReader::new(child.stdout.take().expect("piped stdout")).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(link) = line.split_whitespace().find(|word| is_sign_in_link(word)) {
                let link = link.to_owned();
                // Read on, or the CLI could not print the rest.
                tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
                return Ok(link);
            }
        }
        Err("Claude stopped before giving a sign-in link. Start again.".to_owned())
    };
    #[cfg(unix)]
    let found = async {
        loop {
            if let Some(link) = scratch.link() {
                return Ok(link);
            }
            if let Ok(Some(_)) = child.try_wait() {
                return Err("Claude stopped before giving a sign-in link. Start again.".to_owned());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(LINK_WAIT, found).await.unwrap_or_else(|_| Err("Claude did not give a sign-in link in time. Start again.".to_owned()))
}

/// Runs `claude auth login`. True once it says sign-in worked.
async fn login(state: &Arc<State>, claude: &Instance, flow_id: &str, console: bool, mut cancelled: watch::Receiver<bool>) -> Result<bool, String> {
    let mut command = instances::program(state, &claude.id).await?.command();
    #[cfg(unix)]
    let scratch = Scratch::new(flow_id).map_err(|e| format!("Could not prepare the sign-in: {e}"))?;
    #[cfg(windows)]
    let scratch = Scratch;
    #[cfg(unix)]
    command.env("BROWSER", scratch.script());
    command
        .args(["auth", "login", if console { "--console" } else { "--claudeai" }])
        .stdin(Stdio::piped())
        .stdout(if cfg!(windows) { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|e| format!("Could not start Claude: {e}"))?;
    let mut stdin = child.stdin.take();

    let url = tokio::select! {
        url = link(&scratch, &mut child) => url?,
        () = until_cancelled(&mut cancelled) => return Ok(false),
    };
    if !is_sign_in_link(&url) {
        return Err("Claude returned an invalid sign-in link.".to_owned());
    }
    let interaction = json!({ "type": "browser", "id": "browser", "url": url, "requiresConsent": false, "acceptsCallback": true, "callbackKind": "code" });
    // The code is pasted at most once; after that only the CLI's exit is awaited.
    let mut answer = Some(claude.auth.wait(flow_id, Some(url), interaction));
    loop {
        let pasted = async {
            match answer.as_mut() {
                Some(receiver) => receiver.await.ok(),
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            status = child.wait() => {
                let ok = status.is_ok_and(|s| s.success());
                return if ok { Ok(true) } else { Err("Claude sign-in did not finish. Start again.".to_owned()) };
            }
            pasted = pasted => {
                answer = None;
                if let (Some(Answer::Callback(code)), Some(input)) = (pasted, stdin.as_mut()) {
                    input.write_all(format!("{code}\n").as_bytes()).await.map_err(|_| "Claude stopped taking the code. Start again.".to_owned())?;
                    input.flush().await.ok();
                    claude.auth.verifying(flow_id);
                }
            }
            () = until_cancelled(&mut cancelled) => return Ok(false),
        }
    }
}
