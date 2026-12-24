//! Keeps the computer from sleeping while agents work, as `keepAwakeWhileAgentsWork` asks. The screen
//! may still turn off.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast::error::RecvError;

use crate::State;

/// Work that follows within this time finds the computer still awake.
const GRACE: Duration = Duration::from_secs(60);

fn wanted(state: &State) -> bool {
    state.settings.full().get("keepAwakeWhileAgentsWork").is_none_or(|on| on != false) && state.projects.store.agents_work(false).unwrap_or(false)
}

/// Sleep is held off until this is dropped, or this process ends.
#[cfg(unix)]
type Hold = tokio::process::Child;

#[cfg(unix)]
fn hold() -> Option<Hold> {
    use std::process::Stdio;
    let own = std::process::id().to_string();
    let mut command;
    if cfg!(target_os = "macos") {
        command = crate::process::background("/usr/bin/caffeinate");
        command.args(["-i", "-w", &own]);
    } else {
        // Holds it while the command runs, which is as long as this process does.
        command = crate::process::background("systemd-inhibit");
        command.args(["--what=sleep:idle", "--who=Zerux", "--why=Agents are working", "--mode=block", "tail", "-f", "/dev/null", "--pid", &own]);
    }
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    command.spawn().inspect_err(|error| eprintln!("[keep-awake] {error}")).ok()
}

#[cfg(windows)]
use windows::{Hold, hold};

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Power::{PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest};
    use windows_sys::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
    use windows_sys::Win32::System::Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0};

    /// A power request, which ends when it is closed.
    pub struct Hold(HANDLE);

    // SAFETY: a handle of the kernel's may be used and closed on any thread.
    unsafe impl Send for Hold {}

    impl Drop for Hold {
        fn drop(&mut self) {
            // SAFETY: the handle is this value's own, and closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    pub fn hold() -> Option<Hold> {
        let mut why: Vec<u16> = "Agents are working\0".encode_utf16().collect();
        let context = REASON_CONTEXT { Version: POWER_REQUEST_CONTEXT_VERSION, Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING, Reason: REASON_CONTEXT_0 { SimpleReasonString: why.as_mut_ptr() } };
        // SAFETY: the context and its text outlive the call, which copies them.
        let request = unsafe { PowerCreateRequest(&context) };
        if request.is_null() || request == INVALID_HANDLE_VALUE {
            return None;
        }
        let hold = Hold(request);
        // SAFETY: the request is open.
        (unsafe { PowerSetRequest(request, PowerRequestSystemRequired) } != 0).then_some(hold)
    }
}

pub async fn serve(state: Arc<State>) {
    let mut threads = state.threads.changes.subscribe();
    let mut settings = state.settings.changes.subscribe();
    let mut held: Option<Hold> = None;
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
