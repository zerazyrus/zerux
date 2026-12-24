//! Work Zerux does by itself, and when it may: agents are checked again every so often while the UI
//! is open and in use, unless this computer is locked or saving power. Nothing here runs while no window
//! is connected.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::{Notify, broadcast};

use super::{lock, refresh, refresh_all};
use crate::background_settings::{Resolved, resolve};
use crate::{State, agent, instances};

/// How often the loop looks for work.
const TICK: Duration = Duration::from_secs(5);
/// How long a report of the UI counts when it does not say, and at most.
const LEASE: Duration = Duration::from_secs(45);
const MAX_LEASE: Duration = Duration::from_secs(2 * 60);

/// What one window last said about its use.
struct Lease {
    until: Instant,
    foreground: bool,
    low_power: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Power {
    locked: bool,
    battery: bool,
    low: bool,
}

/// Who uses the UI, and how this Mac is doing.
#[derive(Default)]
pub struct Activity {
    windows: AtomicUsize,
    opened: Notify,
    /// None until a window reports: then only reports count.
    leases: Mutex<Option<HashMap<String, Lease>>>,
    power: tokio::sync::Mutex<Option<(Instant, Power)>>,
}

/// Counts a connected window for as long as its config stream runs.
pub struct Window<'a>(&'a Activity);

impl Drop for Window<'_> {
    fn drop(&mut self) {
        self.0.windows.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Activity {
    /// Whether a window is open.
    pub fn has_window(&self) -> bool {
        self.windows.load(Ordering::Acquire) > 0
    }

    pub fn open(&self) -> Window<'_> {
        self.windows.fetch_add(1, Ordering::AcqRel);
        self.opened.notify_one();
        Window(self)
    }

    /// `server.reportClientActivity`.
    pub fn report(&self, payload: &Value) {
        let is = |key: &str| payload[key] == true;
        let ttl = payload["ttlMs"].as_f64().map_or(LEASE, |ms| Duration::from_millis(ms.max(1_000.0) as u64)).min(MAX_LEASE);
        let lease = Lease { until: Instant::now() + ttl, foreground: is("visible") && (is("focused") || is("recentlyInteracted")), low_power: payload["lowPowerMode"] == "true" };
        let mut leases = lock(&self.leases);
        let leases = leases.get_or_insert_default();
        leases.retain(|_, lease| Instant::now() < lease.until);
        leases.insert(payload["clientId"].as_str().unwrap_or_default().to_owned(), lease);
    }

    /// Whether some window is used in a way that allows background work.
    fn in_use(&self, settings: &Resolved) -> bool {
        match &*lock(&self.leases) {
            None => true,
            Some(leases) => leases.values().any(|lease| {
                Instant::now() < lease.until && !(settings.pause_when_client_low_power() && lease.low_power) && (settings.profile == "performance" || lease.foreground)
            }),
        }
    }

    /// Whether work nobody asked for may run now.
    pub async fn allows(&self, settings: &Resolved) -> bool {
        if !self.in_use(settings) {
            return false;
        }
        if !(settings.pause_when_locked() || settings.pause_when_low_power() || settings.pause_on_battery()) {
            return true;
        }
        let mut known = self.power.lock().await;
        let power = match *known {
            Some((at, power)) if at.elapsed() < Duration::from_millis(settings.power_check_ms()) => power,
            _ => {
                let power = read_power().await;
                *known = Some((Instant::now(), power));
                power
            }
        };
        !paused(settings, power)
    }
}

fn paused(settings: &Resolved, power: Power) -> bool {
    (settings.pause_when_locked() && power.locked) || (settings.pause_when_low_power() && power.low) || (settings.pause_on_battery() && power.battery)
}

/// What the system says of the screen lock and power.
#[cfg(target_os = "macos")]
async fn read_power() -> Power {
    let (root, battery, modes) = tokio::join!(said("/usr/sbin/ioreg", &["-n", "Root", "-d1"]), said("/usr/bin/pmset", &["-g", "batt"]), said("/usr/bin/pmset", &["-g"]));
    Power {
        locked: root.contains("\"IOConsoleLocked\" = Yes"),
        battery: battery.contains("'Battery Power'"),
        low: modes.lines().any(|line| line.split_whitespace().eq(["lowpowermode", "1"])),
    }
}

#[cfg(target_os = "linux")]
async fn read_power() -> Power {
    let session = std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "auto".to_owned());
    let session = ["show-session", &session, "--property=LockedHint", "--value"];
    let (locked, profile) = tokio::join!(said("loginctl", &session), said("powerprofilesctl", &["get"]));
    let supplies = std::fs::read_dir("/sys/class/power_supply").into_iter().flatten().flatten();
    // A mouse has a battery too, but only the computer's own is of the system's scope.
    let discharging = |folder: std::path::PathBuf| {
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap_or_default();
        read("type").trim() == "Battery" && read("scope").trim() != "Device" && read("status").trim() == "Discharging"
    };
    Power { locked: locked.trim() == "yes", battery: supplies.into_iter().any(|supply| discharging(supply.path())), low: profile.trim() == "power-saver" }
}

/// Windows tells nobody who asks whether the screen is locked.
#[cfg(windows)]
async fn read_power() -> Power {
    crate::os::power().map_or_else(Power::default, |power| Power { locked: false, battery: power.on_battery, low: power.saver })
}

/// What a program prints; nothing when it is missing.
#[cfg(unix)]
async fn said(program: &str, args: &[&str]) -> String {
    let mut command = crate::process::background(program);
    command.args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(5), command.output()).await;
    output.ok().and_then(Result::ok).map(|output| String::from_utf8_lossy(&output.stdout).into_owned()).unwrap_or_default()
}

/// What decides how instance `id` runs, to notice when the user changes it.
fn set_up(state: &State) -> HashMap<String, Value> {
    instances::all(state).into_iter().map(|(id, _)| (id.clone(), agent::instance(state, &id))).collect()
}

/// Checks the agents at the start, after a change of their settings, and now and then while
/// the UI is in use.
pub async fn serve(state: Arc<State>) {
    let mut changes = state.settings.changes.subscribe();
    let mut known = set_up(&state);
    tokio::join!(refresh_all(&state), state.providers.sources.refresh(&state, true));
    let mut checked = Instant::now();
    let mut updates = state.settings.full().get("enableProviderUpdateChecks").cloned();
    loop {
        // With no window there is nothing to do but let an unused Codex go.
        let wait = if state.providers.activity.has_window() { TICK } else { Duration::from_secs(60) };
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = state.providers.activity.opened.notified() => {}
            change = changes.recv() => {
                if matches!(change, Err(broadcast::error::RecvError::Closed)) {
                    return;
                }
                let now = set_up(&state);
                for id in known.keys().filter(|id| !now.contains_key(*id)) {
                    state.codex.forget(id);
                    state.claude.forget(id);
                    state.acp.forget(id);
                    lock(&state.providers.extras).remove(id);
                    state.providers.limits.forget(id);
                }
                let changed: Vec<String> = now.iter().filter(|(id, new)| known.get(*id).is_none_or(|old| instances::runs_differently(old, new))).map(|(id, _)| id.clone()).collect();
                known = now;
                state.providers.changed();
                let wanted = state.settings.full().get("enableProviderUpdateChecks").cloned();
                let changed = if wanted == updates { changed } else { known.keys().cloned().collect() };
                updates = wanted;
                if state.providers.sources.outdated(&state) {
                    let state = Arc::clone(&state);
                    tokio::spawn(async move { state.providers.sources.refresh(&state, true).await });
                }
                for id in changed {
                    let state = Arc::clone(&state);
                    tokio::spawn(async move { refresh(&state, &id).await });
                }
                continue;
            }
        }
        state.codex.stop_if_idle().await;
        let settings = resolve(&state.settings.full());
        let every = Duration::from_millis(settings.provider_health_ms());
        let due = !every.is_zero() && checked.elapsed() >= every && state.providers.activity.has_window();
        if due && state.providers.activity.allows(&settings).await {
            tokio::join!(refresh_all(&state), state.providers.sources.refresh(&state, false));
            checked = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings(profile: &str) -> Resolved {
        resolve(json!({ "backgroundActivity": { "profile": profile } }).as_object().unwrap())
    }

    #[test]
    fn a_window_in_the_background_stops_the_work() {
        let activity = Activity::default();
        assert!(activity.in_use(&settings("battery-saver")));
        activity.report(&json!({ "clientId": "w", "visible": true, "focused": false, "recentlyInteracted": false }));
        assert!(!activity.in_use(&settings("battery-saver")));
        assert!(activity.in_use(&settings("performance")));
        activity.report(&json!({ "clientId": "w", "visible": true, "focused": true, "recentlyInteracted": false }));
        assert!(activity.in_use(&settings("battery-saver")));
    }

    #[test]
    fn each_profile_pauses_for_its_own_reasons() {
        let battery = Power { battery: true, ..Power::default() };
        assert!(paused(&settings("battery-saver"), battery));
        assert!(!paused(&settings("performance"), Power { low: true, ..battery }));
        assert!(paused(&settings("performance"), Power { locked: true, ..battery }));
    }
}
