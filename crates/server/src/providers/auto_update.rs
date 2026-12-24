//! Installs new versions of the agents' CLIs by itself, as `autoUpdateProviders` asks: only while
//! no agent works, and only a release that has been the latest for a day, so that one pulled soon
//! after never is.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::{advisory, entry, refresh_all};
use crate::{State, instances};

const FIRST: Duration = Duration::from_secs(5 * 60);
const EVERY: Duration = Duration::from_secs(30 * 60);
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, PartialEq)]
struct Release {
    version: String,
    install_at: i64,
    attempts: u32,
}

/// Whether `latest` is to be installed now. A new release starts its day; a failed install is
/// tried once more, a day later.
fn is_due(seen: &mut Option<Release>, latest: &str, at: i64) -> bool {
    match seen {
        Some(release) if release.version == latest => at >= release.install_at && release.attempts < 2,
        _ => {
            *seen = Some(Release { version: latest.to_owned(), install_at: at + DAY_MS, attempts: 0 });
            false
        }
    }
}

fn may_run(state: &State) -> bool {
    let settings = state.settings.full();
    settings.get("autoUpdateProviders") == Some(&json!(true)) && settings.get("enableProviderUpdateChecks") != Some(&json!(false)) && !state.projects.store.agents_work(true).unwrap_or(true)
}

async fn sweep(state: &Arc<State>, seen: &mut HashMap<PathBuf, Option<Release>>) {
    if !may_run(state) {
        return;
    }
    refresh_all(state).await;
    for (id, driver) in instances::all(state) {
        // Read again each time: an update lands on every instance that runs the same CLI.
        let list = super::list(state);
        let Some(known) = list.iter().find(|known| known["instanceId"] == id.as_str()) else { continue };
        let advisory = &known["versionAdvisory"];
        let Some(latest) = advisory["latestVersion"].as_str().filter(|_| known["enabled"] == true && advisory["status"] == "behind_latest" && advisory["canUpdate"] == true) else { continue };
        let Ok(program) = instances::program(state, &id).await else { continue };
        let at = chrono::Utc::now().timestamp_millis();
        let release = seen.entry(program.binary).or_default();
        if !is_due(release, latest, at) || !may_run(state) {
            continue;
        }
        let answer: Result<Value, Value> = advisory::update(state, &json!({ "provider": driver, "instanceId": id })).await;
        if let Err(error) = answer {
            eprintln!("[auto-update] {id}: {}", error["reason"]);
        }
        eprintln!("[auto-update] {id}: {} is now {}", latest, entry(state, &id)["version"]);
        if let Some(release) = release {
            release.attempts += 1;
            release.install_at = at + DAY_MS;
        }
    }
}

pub async fn serve(state: Arc<State>) {
    let mut seen = HashMap::new();
    tokio::time::sleep(FIRST).await;
    loop {
        sweep(&state, &mut seen).await;
        tokio::time::sleep(EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_waits_a_day_and_is_tried_twice() {
        let mut seen = None;
        assert!(!is_due(&mut seen, "2", 0) && !is_due(&mut seen, "2", DAY_MS - 1));
        assert!(is_due(&mut seen, "2", DAY_MS));
        assert!(!is_due(&mut seen, "3", DAY_MS), "a newer one starts its own day");
        seen.as_mut().unwrap().attempts = 2;
        assert!(!is_due(&mut seen, "3", 9 * DAY_MS));
    }
}
