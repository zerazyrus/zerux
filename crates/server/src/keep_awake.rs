//! Keeps the Mac from sleeping while agents work, as `keepAwakeWhileAgentsWork` asks. The screen
//! may still turn off.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::process::{Child, Command};
use tokio::sync::broadcast::error::RecvError;

use crate::State;

/// Work that follows within this time finds the Mac still awake.
const GRACE: Duration = Duration::from_secs(60);

fn wanted(state: &State) -> bool {
    state.settings.full().get("keepAwakeWhileAgentsWork").is_none_or(|on| on != false) && state.projects.store.agents_work(false).unwrap_or(false)
}

/// Sleep is held off until the child is dropped, or this process ends.
fn hold() -> Option<Child> {
    let mut command = Command::new("/usr/bin/caffeinate");
    command.args(["-i", "-w", &std::process::id().to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    command.spawn().inspect_err(|error| eprintln!("[keep-awake] {error}")).ok()
}

pub async fn serve(state: Arc<State>) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let mut threads = state.threads.changes.subscribe();
    let mut settings = state.settings.changes.subscribe();
    let mut held: Option<Child> = None;
    loop {
        let works = wanted(&state);
        if works && held.is_none() {
            held = hold();
        }
        loop {
            tokio::select! {
                () = tokio::time::sleep(GRACE), if held.is_some() && !works => {
                    held = None;
                    continue;
                }
                change = settings.recv() => if matches!(change, Err(RecvError::Closed)) { return },
                change = threads.recv() => match change {
                    Ok(change) if !matches!(change.event["type"].as_str(), Some("run.created" | "run.updated" | "provider-thread.updated" | "thread.deleted")) => continue,
                    Err(RecvError::Closed) => return,
                    _ => {}
                },
            }
            break;
        }
    }
}
