//! The background activity settings: a profile, or a
//! custom one that changes a base profile. Older clients read and patch the profile and two
//! intervals as settings of their own, so both forms are kept in step.

use serde_json::{Value, json};

use crate::settings::Object;

const PROFILES: [&str; 3] = ["balanced", "performance", "battery-saver"];
const INTERVALS: [&str; 4] = ["automaticGitFetchInterval", "providerHealthRefreshInterval", "hostPowerMonitorActiveInterval", "hostPowerMonitorIdleInterval"];
const PAUSES: [&str; 4] = ["pauseWhenHostLocked", "pauseWhenHostLowPower", "pauseWhenClientLowPower", "pauseWhenOnBattery"];
/// The settings older clients know the profile and its intervals by.
pub const LEGACY: [&str; 3] = ["automaticGitFetchInterval", "providerHealthRefreshInterval", "backgroundActivityProfile"];

/// A profile with every choice made. Intervals are milliseconds; zero turns the work off.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub profile: &'static str,
    intervals: [u64; 4],
    pauses: [bool; 4],
}

impl Resolved {
    pub fn git_fetch_ms(&self) -> u64 {
        self.intervals[0]
    }

    pub fn provider_health_ms(&self) -> u64 {
        self.intervals[1]
    }

    pub fn power_check_ms(&self) -> u64 {
        self.intervals[2]
    }

    pub fn pause_when_locked(&self) -> bool {
        self.pauses[0]
    }

    pub fn pause_when_low_power(&self) -> bool {
        self.pauses[1]
    }

    pub fn pause_when_client_low_power(&self) -> bool {
        self.pauses[2]
    }

    pub fn pause_on_battery(&self) -> bool {
        self.pauses[3]
    }
}

fn profile(name: Option<&str>) -> &'static str {
    PROFILES.into_iter().find(|p| Some(*p) == name).unwrap_or(PROFILES[0])
}

fn preset(name: &'static str) -> Resolved {
    let (intervals, pauses) = match name {
        "performance" => ([15_000, 60_000, 30_000, 120_000], [true, false, false, false]),
        "battery-saver" => ([0, 900_000, 60_000, 600_000], [true; 4]),
        _ => ([30_000, 300_000, 30_000, 300_000], [true, true, true, false]),
    };
    Resolved { profile: name, intervals, pauses }
}

fn resolve_activity(activity: &Value) -> Resolved {
    let custom = activity["profile"] == "custom";
    let mut resolved = preset(profile(activity[if custom { "baseProfile" } else { "profile" }].as_str()));
    if custom {
        for (index, key) in INTERVALS.iter().enumerate() {
            resolved.intervals[index] = activity["overrides"][key].as_u64().unwrap_or(resolved.intervals[index]);
        }
        for (index, key) in PAUSES.iter().enumerate() {
            resolved.pauses[index] = activity["overrides"][key].as_bool().unwrap_or(resolved.pauses[index]);
        }
    }
    resolved
}

/// The shortest settings that resolve to `resolved`.
fn normalize(resolved: &Resolved) -> Value {
    let base = preset(resolved.profile);
    for name in [resolved.profile].into_iter().chain(PROFILES) {
        let candidate = preset(name);
        if candidate.intervals == resolved.intervals && candidate.pauses == resolved.pauses {
            return json!({ "schemaVersion": 1, "profile": name, "overrides": {} });
        }
    }
    let mut overrides = Object::new();
    for (index, key) in INTERVALS.iter().enumerate().filter(|(i, _)| resolved.intervals[*i] != base.intervals[*i]) {
        overrides.insert((*key).into(), json!(resolved.intervals[index]));
    }
    for (index, key) in PAUSES.iter().enumerate().filter(|(i, _)| resolved.pauses[*i] != base.pauses[*i]) {
        overrides.insert((*key).into(), json!(resolved.pauses[index]));
    }
    json!({ "schemaVersion": 1, "profile": "custom", "baseProfile": resolved.profile, "overrides": overrides })
}

/// The profile in force. Settings an older version wrote hold only the older keys.
pub fn resolve(settings: &Object) -> Resolved {
    let activity = settings.get("backgroundActivity").unwrap_or(&Value::Null);
    let untouched = matches!(activity["profile"].as_str(), None | Some("balanced")) && activity["baseProfile"].is_null();
    if !untouched {
        return resolve_activity(activity);
    }
    let mut resolved = preset(profile(settings.get(LEGACY[2]).and_then(Value::as_str)));
    for index in 0..2 {
        resolved.intervals[index] = settings.get(LEGACY[index]).and_then(Value::as_u64).unwrap_or(resolved.intervals[index]);
    }
    resolved
}

/// Applies the background keys of `patch` to `next`, which still holds the current ones.
pub fn apply(next: &mut Object, patch: &Object) {
    let current = resolve(next);
    let legacy = |key: &str| patch.get(key).and_then(Value::as_u64);
    let mut resolved = if let Some(Value::Object(change)) = patch.get("backgroundActivity") {
        let mut activity = normalize(&current);
        for (key, value) in change {
            activity[key] = value.clone();
        }
        resolve_activity(&activity)
    } else {
        let mut resolved = patch.get(LEGACY[2]).map_or(current, |name| preset(profile(name.as_str())));
        for index in 0..2 {
            resolved.intervals[index] = legacy(LEGACY[index]).unwrap_or(resolved.intervals[index]);
        }
        resolved
    };
    let activity = normalize(&resolved);
    resolved.profile = resolve_activity(&activity).profile;
    next.insert("backgroundActivity".into(), activity);
    next.insert(LEGACY[0].into(), json!(resolved.git_fetch_ms()));
    next.insert(LEGACY[1].into(), json!(resolved.provider_health_ms()));
    next.insert(LEGACY[2].into(), json!(resolved.profile));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patched(current: &Object, patch: Value) -> Object {
        let mut next = current.clone();
        apply(&mut next, patch.as_object().unwrap());
        next
    }

    #[test]
    fn one_changed_interval_makes_the_profile_custom_and_changing_it_back_does_not() {
        let custom = patched(&Object::new(), json!({ "automaticGitFetchInterval": 60_000 }));
        assert_eq!(custom["backgroundActivity"], json!({ "schemaVersion": 1, "profile": "custom", "baseProfile": "balanced", "overrides": { "automaticGitFetchInterval": 60_000 } }));
        assert_eq!((&custom["backgroundActivityProfile"], &custom["automaticGitFetchInterval"]), (&json!("balanced"), &json!(60_000)));
        // The other interval joins it.
        let both = patched(&custom, json!({ "providerHealthRefreshInterval": 0 }));
        assert_eq!(both["backgroundActivity"]["overrides"], json!({ "automaticGitFetchInterval": 60_000, "providerHealthRefreshInterval": 0 }));
        let back = patched(&custom, json!({ "automaticGitFetchInterval": 30_000 }));
        assert_eq!(back["backgroundActivity"], json!({ "schemaVersion": 1, "profile": "balanced", "overrides": {} }));
    }

    #[test]
    fn a_profile_sets_the_older_keys_too() {
        let saver = patched(&Object::new(), json!({ "backgroundActivity": { "profile": "battery-saver", "overrides": {} } }));
        assert_eq!((&saver["automaticGitFetchInterval"], &saver["providerHealthRefreshInterval"]), (&json!(0), &json!(900_000)));
        assert!(resolve(&saver).pause_on_battery());
        // An older client picks a profile by the older key.
        let performance = patched(&saver, json!({ "backgroundActivityProfile": "performance" }));
        assert_eq!(performance["backgroundActivity"]["profile"], "performance");
        // Settings from before `backgroundActivity` keep their meaning.
        let old = json!({ "automaticGitFetchInterval": 5_000 });
        assert_eq!(resolve(old.as_object().unwrap()).git_fetch_ms(), 5_000);
    }
}
