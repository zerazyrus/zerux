//! How much of an account's plan is used: what each agent says of it, in the form the UI draws
//! as bars.
//!
//! - [`sources`]: accounts read from an address the user gave instead of from an agent.
//! - [`hub`]: the accounts a CLIProxyAPI hub pools.

mod hub;
pub mod sources;

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::auth::iso;
use crate::limit_recovery::reset_of;
use crate::threads::now;

const SESSION: u64 = 5 * 60;
const DAY: u64 = 24 * 60;
const WEEK: u64 = 7 * 24 * 60;
const MONTH: u64 = 30 * 24 * 60;

fn clamp(percent: f64) -> f64 {
    if percent.is_finite() { percent.clamp(0.0, 100.0) } else { 0.0 }
}

fn window(id: &str, kind: &str, label: &str, used: f64, resets_at: Option<String>, minutes: Option<u64>) -> Value {
    let mut window = json!({ "id": id, "kind": kind, "label": label, "usedPercent": clamp(used) });
    if let Some(at) = resets_at {
        window["resetsAt"] = json!(at);
    }
    if let Some(minutes) = minutes {
        window["windowDurationMins"] = json!(minutes);
    }
    window
}

/// Limits as just read: shortest window first.
fn limits(mut windows: Vec<Value>) -> Value {
    let place = |window: &Value| ["session", "weekly", "monthly"].iter().position(|kind| window["kind"] == *kind).unwrap_or(3);
    windows.sort_by(|a, b| place(a).cmp(&place(b)).then_with(|| a["id"].as_str().cmp(&b["id"].as_str())));
    json!({ "checkedAt": now(), "windows": windows })
}

/// Limits that could not be read (`probeFailed`), or that the account does not have.
pub fn unavailable(reason: &str, message: Option<&str>) -> Value {
    let mut limits = json!({ "checkedAt": now(), "windows": [], "unavailable": { "reason": reason } });
    if let Some(message) = message {
        limits["unavailable"]["message"] = json!(message);
    }
    limits
}

fn iso_of(text: &Value) -> Option<String> {
    let at = DateTime::parse_from_rfc3339(text.as_str()?).ok()?.with_timezone(&Utc);
    (at.timestamp() > 0).then(|| iso(at))
}

/// The windows of a Codex `RateLimitSnapshot`. Limits of one model are not the account's.
pub fn codex_windows(snapshot: &Value) -> Vec<Value> {
    if snapshot["limitId"].as_str().is_some_and(|id| id != "codex") {
        return Vec::new();
    }
    let monthly = matches!(snapshot["planType"].as_str(), Some("free" | "go"));
    let mut windows = Vec::new();
    for (id, usual) in [("primary", if monthly { MONTH } else { SESSION }), ("secondary", WEEK)] {
        let Some(used) = snapshot[id]["usedPercent"].as_f64() else { continue };
        let minutes = snapshot[id]["windowDurationMins"].as_f64().map_or(usual, |minutes| minutes.max(0.0) as u64);
        let (kind, label) = match minutes {
            MONTH.. => ("monthly", "Monthly"),
            WEEK.. => ("weekly", "Weekly"),
            _ => ("session", "Session"),
        };
        windows.push(window(id, kind, label, used, reset_of(&snapshot[id]["resetsAt"]), Some(minutes)));
    }
    let own = &snapshot["individualLimit"];
    if let Some(left) = own["remainingPercent"].as_f64() {
        windows.push(window("individual", "monthly", "Monthly credit limit", 100.0 - left, reset_of(&own["resetsAt"]), None));
    }
    windows
}

/// Codex's `account/rateLimits/read`.
pub fn codex(answer: &Value) -> Value {
    let main = Some(&answer["rateLimitsByLimitId"]["codex"]).filter(|snapshot| snapshot.is_object()).unwrap_or(&answer["rateLimits"]);
    let mut limits = limits(codex_windows(main));
    let credits = &answer["rateLimitResetCredits"];
    if let Some(count) = credits["availableCount"].as_i64() {
        limits["resetCredits"] = json!({ "availableCount": count.max(0) });
        let open = credits["credits"].as_array().into_iter().flatten().filter(|credit| credit["status"] == "available");
        if let Some(next) = open.filter_map(|credit| reset_of(&credit["expiresAt"])).min() {
            limits["resetCredits"]["nextExpiresAt"] = json!(next);
        }
    }
    limits
}

fn scoped_id(model: &str) -> String {
    let mut id = "seven_day_".to_owned();
    for part in model.to_lowercase().split_inclusive(|c: char| !c.is_ascii_alphanumeric()) {
        let word = part.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
        id.push_str(word);
        if word.len() < part.len() && !id.ends_with('_') {
            id.push('_');
        }
    }
    id
}

/// How much of the monthly spending cap is used, when there is one.
fn claude_spend(limits: &Value) -> Option<f64> {
    let percent = |used: &Value, limit: &Value| {
        let (used, limit) = (used.as_f64().filter(|used| *used >= 0.0)?, limit.as_f64().filter(|limit| *limit > 0.0)?);
        Some(used / limit * 100.0)
    };
    let spend = &limits["spend"];
    let (used, cap) = (&spend["used"], &spend["limit"]);
    // Amounts compare only in one currency and scale.
    let alike = spend["enabled"] == true && used["currency"].as_str().is_some_and(|currency| !currency.is_empty()) && used["currency"] == cap["currency"] && used["exponent"] == cap["exponent"];
    if let Some(percent) = alike.then(|| percent(&used["amount_minor"], &cap["amount_minor"])).flatten() {
        return Some(percent);
    }
    let extra = &limits["extra_usage"];
    (extra["is_enabled"] == true).then(|| percent(&extra["used_credits"], &extra["monthly_limit"]).or(extra["utilization"].as_f64().filter(|used| *used >= 0.0))).flatten()
}

/// Claude's `get_usage`. An account paid by the token has no windows.
pub fn claude(answer: &Value) -> Value {
    let told = &answer["rate_limits"];
    if answer["rate_limits_available"] != true {
        return unavailable("unsupported", None);
    }
    if !told.is_object() {
        return unavailable("probeFailed", None);
    }
    let mut windows = Vec::new();
    for (id, kind, label, minutes) in [("five_hour", "session", "Session", SESSION), ("seven_day", "weekly", "Weekly", WEEK)] {
        if let Some(used) = told[id]["utilization"].as_f64() {
            windows.push(window(id, kind, label, used, iso_of(&told[id]["resets_at"]), Some(minutes)));
        }
    }
    for entry in told["model_scoped"].as_array().into_iter().flatten() {
        if let (Some(name), Some(used)) = (entry["display_name"].as_str(), entry["utilization"].as_f64()) {
            windows.push(window(&scoped_id(name), "weekly", name, used, iso_of(&entry["resets_at"]), Some(WEEK)));
        }
    }
    if let Some(used) = claude_spend(told) {
        windows.push(window("monthly_spend", "monthly", "Monthly spend", used, None, None));
    }
    let mut limits = limits(windows);
    if told["extra_usage"]["is_enabled"] == true && told["extra_usage"]["monthly_limit"] == 0 {
        limits["zeroSpendCap"] = json!(true);
    }
    limits
}

/// The window a `rate_limit_event` of a Claude turn tells of; its share is 0 to 1.
pub fn claude_event(info: &Value) -> Option<Value> {
    let used = info["utilization"].as_f64()? * 100.0;
    let resets_at = reset_of(&info["resetsAt"]);
    match info["rateLimitType"].as_str()? {
        "five_hour" => Some(window("five_hour", "session", "Session", used, resets_at, Some(SESSION))),
        "seven_day" => Some(window("seven_day", "weekly", "Weekly", used, resets_at, Some(WEEK))),
        _ => None,
    }
}

/// `agy usage --json`: Gemini and the other makers' models are metered apart.
pub fn antigravity(answer: &Value) -> Value {
    let mut windows = Vec::new();
    for group in answer["command"]["data"]["groups"].as_array().into_iter().flatten() {
        let name = group["name"].as_str().unwrap_or_default().trim();
        let name = name.strip_suffix(" Models").or(name.strip_suffix(" models")).unwrap_or(name);
        for bucket in group["buckets"].as_array().into_iter().flatten() {
            let (Some(id), Some(left)) = (bucket["id"].as_str(), bucket["remaining_fraction"].as_f64()) else { continue };
            let family = match name {
                "" if id.starts_with("gemini-") => "Gemini",
                "" if id.starts_with("3p-") => "Claude and GPT",
                "" => "Antigravity",
                name => name,
            };
            let (kind, own, minutes) = match bucket["window"].as_str() {
                Some("5h") => ("session", "Session", Some(SESSION)),
                Some("weekly") => ("weekly", "Weekly", Some(WEEK)),
                _ => ("other", "", None),
            };
            let label = match (kind, family.eq_ignore_ascii_case("gemini")) {
                ("other", _) => format!("{family} {}", bucket["name"].as_str().map(str::trim).filter(|name| !name.is_empty()).unwrap_or("quota")),
                (_, true) => own.to_owned(),
                _ => format!("{family} {kind}"),
            };
            windows.push(window(id, kind, &label, (1.0 - left) * 100.0, iso_of(&bucket["reset_time"]), minutes));
        }
    }
    if answer["status"] != "SUCCESS" || windows.is_empty() {
        return unavailable("probeFailed", Some("Antigravity did not return usable quota information."));
    }
    // As listed: Gemini first, the UI's own order.
    json!({ "checkedAt": now(), "windows": windows })
}

/// The CloudGO gateway's `/quota`: one budget for the models of all `vendors`, or None when the
/// key has none.
pub fn cloudgo(quota: &Value, vendors: [&str; 2]) -> Option<Value> {
    let mut windows = Vec::new();
    let mut budget = |id: &str, kind: &str, label: &str, minutes: Option<u64>, [source, used, over, reset]: [&str; 4]| {
        let Some(used) = quota[used].as_f64().filter(|_| quota[source].as_str().is_some_and(|source| source != "none")) else { return };
        let used = if quota[over] == true { 100.0 } else { used };
        let mut window = window(id, kind, label, used, iso_of(&quota[reset]), minutes);
        window["providerIds"] = json!(vendors);
        windows.push(window);
    };
    // It refills all the time, so it has no pace to keep: its length only names it.
    let label = match quota["window_seconds"].as_u64().unwrap_or(0) {
        0 => "CloudGO".to_owned(),
        seconds if seconds % 3600 == 0 => format!("CloudGO {}h", seconds / 3600),
        seconds => format!("CloudGO {}m", seconds.div_ceil(60)),
    };
    budget("cloudgo_window", "session", &label, None, ["budget_source", "used_percent", "exceeded", "window_reset_at"]);
    budget("cloudgo_day", "other", "CloudGO day", Some(DAY), ["daily_budget_source", "daily_used_percent", "daily_exceeded", "daily_reset_at"]);
    (!windows.is_empty()).then(|| limits(windows))
}

/// The limits of each agent instance as last known.
pub struct Limits {
    /// With the account (the entry's `auth`) they are of.
    known: Mutex<HashMap<String, (Value, Value)>>,
    changes: broadcast::Sender<()>,
}

impl Limits {
    pub fn new(changes: broadcast::Sender<()>) -> Limits {
        Limits { known: Mutex::default(), changes }
    }

    fn known(&self) -> std::sync::MutexGuard<'_, HashMap<String, (Value, Value)>> {
        self.known.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Those of instance `id`, unless another account signed in since.
    pub fn of(&self, id: &str, account: &Value) -> Option<Value> {
        self.known().get(id).filter(|(of, _)| of == account).map(|(_, limits)| limits.clone())
    }

    pub fn forget(&self, id: &str) {
        self.known().remove(id);
    }

    /// Keeps what a check read; one that failed leaves the last good bars.
    pub fn checked(&self, id: &str, account: &Value, limits: Value) {
        let mut known = self.known();
        let failed = limits["unavailable"]["reason"] == "probeFailed";
        if !(failed && known.get(id).is_some_and(|(of, last)| of == account && last["unavailable"].is_null())) {
            known.insert(id.to_owned(), (account.clone(), limits));
            drop(known);
            let _ = self.changes.send(());
        }
    }

    /// Takes in windows an agent told of during a turn. They come with every step, mostly unchanged.
    pub fn told(&self, id: &str, windows: Vec<Value>) {
        let mut known = self.known();
        // Without a check there is nothing to add to yet.
        let Some(last) = known.get_mut(id).map(|(_, last)| last).filter(|last| last["unavailable"].is_null()) else { return };
        let mut changed = false;
        for mut window in windows {
            let Some(kept) = last["windows"].as_array_mut() else { return };
            match kept.iter_mut().find(|kept| kept["id"] == window["id"]) {
                Some(kept) => {
                    if window["resetsAt"].is_null() && !kept["resetsAt"].is_null() {
                        window["resetsAt"] = kept["resetsAt"].clone();
                    }
                    if *kept == window {
                        continue;
                    }
                    *kept = window;
                }
                None => kept.push(window),
            }
            changed = true;
        }
        if changed {
            last["checkedAt"] = json!(now());
            drop(known);
            let _ = self.changes.send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(limits: &Value) -> Vec<(&str, &str, f64)> {
        limits["windows"].as_array().unwrap().iter().map(|w| (w["id"].as_str().unwrap(), w["label"].as_str().unwrap(), w["usedPercent"].as_f64().unwrap())).collect()
    }

    #[test]
    fn codex_windows_are_named_by_their_length() {
        let answer = json!({ "rateLimits": { "limitId": "other", "primary": { "usedPercent": 1 } }, "rateLimitsByLimitId": { "codex": {
            "limitId": "codex", "planType": "plus", "primary": { "usedPercent": 130, "resetsAt": 1_800_000_000 }, "secondary": { "usedPercent": 20.5, "windowDurationMins": 10080 } } },
            "rateLimitResetCredits": { "availableCount": 2, "credits": [{ "status": "used", "expiresAt": 1 }, { "status": "available", "expiresAt": 1_800_000_000 }] } });
        let limits = codex(&answer);
        assert_eq!(rows(&limits), [("primary", "Session", 100.0), ("secondary", "Weekly", 20.5)]);
        assert_eq!(limits["resetCredits"], json!({ "availableCount": 2, "nextExpiresAt": "2027-01-15T08:00:00.000Z" }));
        assert_eq!(rows(&codex(&json!({ "rateLimits": { "planType": "free", "primary": { "usedPercent": 5 } } }))), [("primary", "Monthly", 5.0)]);
        assert!(codex_windows(&json!({ "limitId": "spark", "primary": { "usedPercent": 5 } })).is_empty());
    }

    #[test]
    fn the_gateway_has_a_refilling_and_a_daily_budget() {
        let mut quota = json!({ "budget_source": "team_policy", "used_percent": 12.5, "window_seconds": 14400, "window_reset_at": "2026-12-24T14:33:35.076+07:00", "exceeded": false,
            "daily_budget_source": "team_policy", "daily_used_percent": 99.2, "daily_reset_at": "2026-12-25T00:00:00+07:00", "daily_exceeded": true });
        let limits = cloudgo(&quota, ["a", "b"]).unwrap();
        assert_eq!(rows(&limits), [("cloudgo_window", "CloudGO 4h", 12.5), ("cloudgo_day", "CloudGO day", 100.0)]);
        assert_eq!((&limits["windows"][1]["resetsAt"], &limits["windows"][1]["providerIds"]), (&json!("2026-12-24T17:00:00.000Z"), &json!(["a", "b"])));
        quota["budget_source"] = json!("none");
        assert_eq!(rows(&cloudgo(&quota, ["a", "b"]).unwrap()).len(), 1);
        assert_eq!(cloudgo(&json!({ "budget_source": "none", "used_percent": null }), ["a", "b"]), None);
    }

    #[test]
    fn claude_shows_windows_models_and_spending() {
        assert_eq!(claude(&json!({ "rate_limits_available": false, "rate_limits": null }))["unavailable"]["reason"], "unsupported");
        let limits = claude(&json!({ "rate_limits_available": true, "rate_limits": {
            "five_hour": { "utilization": 12, "resets_at": "2026-12-23T10:00:00+00:00" }, "seven_day": { "utilization": null, "resets_at": null },
            "model_scoped": [{ "display_name": "Opus 5.5", "utilization": 40, "resets_at": null }],
            "extra_usage": { "is_enabled": true, "monthly_limit": 200, "used_credits": 50, "utilization": 9 } } }));
        assert_eq!(rows(&limits), [("five_hour", "Session", 12.0), ("seven_day_opus_5_5", "Opus 5.5", 40.0), ("monthly_spend", "Monthly spend", 25.0)]);
        assert_eq!(limits["windows"][0]["resetsAt"], "2026-12-23T10:00:00.000Z");
    }

    #[test]
    fn antigravity_meters_two_groups() {
        let limits = antigravity(&json!({ "status": "SUCCESS", "command": { "name": "usage", "data": { "groups": [
            { "name": "Gemini Models", "buckets": [{ "id": "gemini-5h", "window": "5h", "remaining_fraction": 0.75, "reset_time": "2026-12-23T12:53:28Z" }] },
            { "name": "Claude and GPT models", "buckets": [{ "id": "3p-weekly", "window": "weekly", "remaining_fraction": 1, "reset_time": "1970-01-01T00:00:00Z" }] } ] } } }));
        assert_eq!(rows(&limits), [("gemini-5h", "Session", 25.0), ("3p-weekly", "Claude and GPT weekly", 0.0)]);
        assert!(limits["windows"][1]["resetsAt"].is_null());
    }

    #[test]
    fn a_failed_check_keeps_the_bars_and_a_turn_moves_them() {
        let (changes, mut told) = broadcast::channel(8);
        let limits = Limits::new(changes);
        limits.told("c", codex_windows(&json!({ "primary": { "usedPercent": 1 } })));
        let me = json!({ "email": "a@b.c" });
        assert_eq!(limits.of("c", &me), None);
        limits.checked("c", &me, codex(&json!({ "rateLimits": { "primary": { "usedPercent": 1, "resetsAt": 1_800_000_000 }, "secondary": { "usedPercent": 7 } } })));
        limits.checked("c", &me, unavailable("probeFailed", None));
        limits.told("c", codex_windows(&json!({ "primary": { "usedPercent": 3 }, "secondary": null })));
        let now = limits.of("c", &me).unwrap();
        assert_eq!(rows(&now), [("primary", "Session", 3.0), ("secondary", "Weekly", 7.0)]);
        assert_eq!(now["windows"][0]["resetsAt"], "2027-01-15T08:00:00.000Z");
        limits.told("c", codex_windows(&json!({ "primary": { "usedPercent": 3 } })));
        assert_eq!((told.try_recv().is_ok(), told.try_recv().is_ok(), told.try_recv().is_ok()), (true, true, false));
        assert_eq!(limits.of("c", &json!({ "email": "other" })), None);
    }
}
