//! Threads an agent's usage limit stopped: what the limit was, when it
//! resets, and going on by itself or sleeping until then.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use chrono::{DateTime, Local, NaiveDate, TimeDelta, TimeZone, Utc};
use regex::Regex;
use serde_json::{Map, Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::auth::iso;
use crate::storage::ms;
use crate::thread_changes::thread_event;
use crate::threads::array;
use crate::{State, orchestration};

/// Waits before a refused "go on" that names no later reset is tried again.
const BACKOFF_MINUTES: [i64; 3] = [2, 5, 15];
/// A reset this long ago arms nothing: the user has moved on.
const MAX_OVERDUE_MS: i64 = 24 * 60 * 60 * 1000;
/// Also covers a clock that jumped, as after sleep.
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// The run that ended last, or one still going.
fn latest_executed(projection: &Value) -> Option<&Value> {
    let ran = |run: &&Value| run["status"] != "queued" && !(run["status"] == "cancelled" && run["startedAt"].is_null());
    array(projection, "runs").iter().filter(ran).max_by_key(|run| (ms(&run["completedAt"]).unwrap_or(i64::MAX), run["ordinal"].as_u64()))
}

/// Why `run` failed, as its last error says.
fn failure<'a>(projection: &'a Value, run: &Value) -> Option<&'a Value> {
    if run["status"] != "failed" {
        return None;
    }
    let of_run = |item: &&Value| item["type"] == "error" && item["status"] == "failed" && item["runId"] == run["id"] && item["nodeId"] == run["rootNodeId"];
    array(projection, "turnItems").iter().filter(of_run).max_by_key(|item| (ms(&item["updatedAt"]), item["ordinal"].as_u64())).map(|item| &item["failure"])
}

/// The error fields of the thread's sidebar row.
pub fn summary(projection: &Value) -> Value {
    let failure = latest_executed(projection).and_then(|run| failure(projection, run)).cloned().unwrap_or_default();
    json!({
        "lastError": failure["message"], "lastErrorClass": failure["class"], "lastErrorCode": failure["code"],
        "usageLimitResetAt": if failure["class"] == "usage_limit" { failure["resetAt"].clone() } else { Value::Null },
    })
}

fn ended(run: &Value) -> i64 {
    ms(&run["completedAt"]).or(ms(&run["requestedAt"])).unwrap_or(0)
}

/// The limit that failed `run`: its reset, if that is after the run ended.
fn later_reset(projection: &Value, run: &Value) -> Option<Option<String>> {
    let failure = failure(projection, run).filter(|failure| failure["class"] == "usage_limit")?;
    Some(failure["resetAt"].as_str().filter(|_| ms(&failure["resetAt"]) > Some(ended(run))).map(str::to_owned))
}

/// The run a limit stopped, if it is the thread's latest, and when it can go on.
fn blocked(projection: &Value) -> Option<(&Value, Option<String>)> {
    let run = latest_executed(projection)?;
    if let Some(reset) = later_reset(projection, run)? {
        return Some((run, Some(reset)));
    }
    let (mut refusals, mut at) = (0, Some(run));
    while let Some(run) = at.filter(|run| refusals <= BACKOFF_MINUTES.len() && run["usageLimitContinuationOfRunId"].is_string() && later_reset(projection, run) == Some(None)) {
        refusals += 1;
        at = array(projection, "runs").iter().find(|earlier| earlier["id"] == run["usageLimitContinuationOfRunId"]);
    }
    let retry = refusals.checked_sub(1).and_then(|step| BACKOFF_MINUTES.get(step)).and_then(|minutes| DateTime::from_timestamp_millis(ended(run) + minutes * 60_000));
    Some((run, retry.map(iso)))
}

pub fn is_limited(projection: &Value) -> bool {
    blocked(projection).is_some()
}

fn asks_user(projection: &Value) -> bool {
    array(projection, "runtimeRequests").iter().any(|request| request["status"] == "pending")
}

/// `thread.metadata.update` with `limitRecovery`: the user, or the settings, choose what happens
/// at the reset.
pub fn plan_update(projection: &Value, wanted: &Value, command_id: &str) -> Result<Vec<Value>, String> {
    let thread = &projection["thread"];
    let at = Utc::now().timestamp_millis();
    let mut next = wanted.clone();
    if !wanted.is_null() {
        let reset = ms(&wanted["resetAt"]);
        if wanted["snooze"] == true && reset <= Some(at) {
            return Err("The reset time has passed. Retry the thread manually.".to_owned());
        }
        if thread["settledOverride"] == "settled" {
            return Err("The thread is settled. Un-settle it to resume at the reset.".to_owned());
        }
        let current = blocked(projection).is_some_and(|(run, reset)| run["id"] == wanted["runId"] && reset.as_deref() == wanted["resetAt"].as_str());
        if reset.is_none() || !current || !thread["archivedAt"].is_null() || asks_user(projection) {
            return Err("The provider limit changed before recovery could be configured.".to_owned());
        }
        let known = &thread["limitRecovery"];
        let same = known["runId"] == wanted["runId"] && known["resetAt"] == wanted["resetAt"];
        for key in ["autoResume", "snooze"] {
            if wanted.get(key).is_none() {
                next[key] = json!(same && known[key] == true);
            }
        }
        next["requestId"] = json!(command_id);
    }
    Ok(vec![thread_event(projection, "thread.metadata-updated", |thread, now| {
        if next["snooze"] == true {
            thread["snoozedUntil"] = next["resetAt"].clone();
            thread["snoozedAt"] = json!(now);
        } else if thread["limitRecovery"]["snooze"] == true && ms(&thread["snoozedUntil"]).is_some_and(|until| Some(until) == ms(&thread["limitRecovery"]["resetAt"])) {
            thread["lastSnoozeWakeAt"] = json!(now);
            (thread["snoozedUntil"], thread["snoozedAt"]) = (Value::Null, Value::Null);
        }
        thread["limitRecovery"] = next;
    })])
}

/// Stop also calls off going on by itself, and keeps the settings from arming it for this limit.
pub fn stop_events(projection: &Value, command_id: &str) -> Vec<Value> {
    let known = &projection["thread"]["limitRecovery"];
    let current = blocked(projection).and_then(|(run, reset)| reset.map(|reset| json!({ "runId": run["id"], "resetAt": reset, "autoResume": false, "snooze": false })));
    let mut next = match current {
        Some(current) if known["runId"] != current["runId"] || known["resetAt"] != current["resetAt"] => current,
        _ if known["autoResume"] == true => known.clone(),
        _ => return Vec::new(),
    };
    next["autoResume"] = json!(false);
    next["requestId"] = json!(command_id);
    vec![thread_event(projection, "thread.metadata-updated", |thread, _| thread["limitRecovery"] = next)]
}

/// Whether the message that goes on after a limit still has the run it was made for.
pub fn check_continuation(projection: &Value, command: &Map<String, Value>) -> Result<(), String> {
    let Some(of) = command.get("usageLimitContinuationOfRunId") else { return Ok(()) };
    let (thread, at) = (&projection["thread"], Utc::now().timestamp_millis());
    let recovery = &thread["limitRecovery"];
    let holds = blocked(projection).is_some_and(|(run, reset)| {
        run["id"] == *of && recovery["runId"] == *of && recovery["resetAt"].as_str() == reset.as_deref() && run["providerInstanceId"] == thread["providerInstanceId"]
    });
    let due = ms(&recovery["resetAt"]).is_some_and(|reset| reset <= at) && ms(&thread["snoozedUntil"]).is_none_or(|until| until <= at);
    let asked = recovery["autoResume"] == true && recovery["requestId"] == *command.get("usageLimitRecoveryRequestId").unwrap_or(&Value::Null);
    if holds && due && asked && thread["archivedAt"].is_null() && thread["settledOverride"] != "settled" && !asks_user(projection) { Ok(()) } else { Err("The provider limit changed before the thread could go on.".to_owned()) }
}

/// What to do about a limited thread now, or else when to look again.
fn step(projection: &Value, resumes: bool, snoozes: bool, at: i64) -> Result<Value, Option<i64>> {
    let thread = &projection["thread"];
    let Some((run, Some(reset_at))) = blocked(projection) else { return Err(None) };
    let reset = ms(&json!(reset_at)).ok_or(None)?;
    if !thread["archivedAt"].is_null() || !thread["deletedAt"].is_null() || thread["settledOverride"] == "settled" || asks_user(projection) {
        return Err(None);
    }
    let identity = format!("{}:{}:{reset}", thread["id"].as_str().unwrap_or_default(), run["id"].as_str().unwrap_or_default());
    let recovery = &thread["limitRecovery"];
    if recovery["runId"] != run["id"] || recovery["resetAt"].as_str() != Some(&reset_at) {
        // Choosing it for the limit before holds when going on was refused.
        let resumes = resumes || (recovery["autoResume"] == true && !run["usageLimitContinuationOfRunId"].is_null() && recovery["runId"] == run["usageLimitContinuationOfRunId"]);
        let snoozes = snoozes && reset > at;
        if at - reset > MAX_OVERDUE_MS || !(resumes || snoozes) {
            return Err(None);
        }
        return Ok(json!({
            "type": "thread.metadata.update", "commandId": format!("limit-arm:{identity}"), "threadId": thread["id"],
            "limitRecovery": { "runId": run["id"], "resetAt": reset_at, "autoResume": resumes, "snooze": snoozes },
        }));
    }
    if recovery["autoResume"] != true {
        return Err(None);
    }
    let due = reset.max(ms(&thread["snoozedUntil"]).unwrap_or(0));
    if due > at {
        return Err(Some(due));
    }
    let id = format!("limit-resume:{identity}:{}", recovery["requestId"].as_str().unwrap_or_default());
    Ok(json!({
        "type": "message.dispatch", "commandId": id, "messageId": id, "threadId": thread["id"],
        "usageLimitContinuationOfRunId": run["id"], "usageLimitRecoveryRequestId": recovery["requestId"],
        "text": "Continue where you left off.", "attachments": [], "dispatchMode": { "type": "start_immediately" }, "createdBy": "agent", "creationSource": "server",
    }))
}

/// Handles every limited thread once, and says when the next one is due.
async fn sweep(state: &Arc<State>) -> Option<i64> {
    let (resumes, snoozes) = {
        let settings = state.settings.full();
        (settings.get("autoResumeLimitedThreads") == Some(&json!(true)), settings.get("snoozeLimitedThreads") == Some(&json!(true)))
    };
    let mut next: Option<i64> = None;
    for id in state.projects.store.limited_threads().ok()? {
        let Ok(Some((projection, _))) = state.projects.store.thread(&id) else { continue };
        match step(&projection, resumes, snoozes, Utc::now().timestamp_millis()) {
            Ok(command) => {
                if let Err(error) = orchestration::dispatch_command(Arc::clone(state), command).await {
                    eprintln!("[limits] {id}: {}", error["message"]);
                }
            }
            Err(due) => next = next.into_iter().chain(due).min(),
        }
    }
    next
}

pub async fn serve(state: Arc<State>) {
    let mut threads = state.threads.changes.subscribe();
    let mut settings = state.settings.changes.subscribe();
    let mut due = sweep(&state).await;
    loop {
        let wait = due.map(|due| Duration::from_millis((due - Utc::now().timestamp_millis()).max(0) as u64).min(LONGEST_WAIT));
        tokio::select! {
            () = tokio::time::sleep(wait.unwrap_or_default()), if wait.is_some() => {}
            change = settings.recv() => if matches!(change, Err(RecvError::Closed)) { return },
            change = threads.recv() => match change {
                Ok(change) if concerns(&change.event) => {}
                Ok(_) => continue,
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            },
        }
        due = sweep(&state).await;
    }
}

/// Whether `event` can make a thread limited, or change what is to be done about it.
fn concerns(event: &Value) -> bool {
    match event["type"].as_str().unwrap_or_default() {
        "run.updated" => event["payload"]["status"] == "failed",
        "runtime-request.updated" | "thread.metadata-updated" | "thread.unsettled" | "thread.unsnoozed" | "thread.unarchived" => true,
        _ => false,
    }
}

/// The moment `seconds` after 1970, as Claude and Codex name a reset.
pub fn reset_of(seconds: &Value) -> Option<String> {
    let seconds = seconds.as_f64().filter(|seconds| *seconds > 0.0)?;
    DateTime::from_timestamp_millis((seconds * 1000.0) as i64).map(iso)
}

/// Codex's reset: when every used-up window of its `rateLimits` is over, else the local time its
/// message names ("Try again at 3:37 PM.", "try again at Nov 11th, 2026 3:37 PM.").
pub fn codex_reset(limits: &Value, message: &str) -> Option<String> {
    let used_up: Vec<&Value> = ["primary", "secondary"].iter().map(|key| &limits[*key]).filter(|window| window["usedPercent"].as_f64() >= Some(100.0)).collect();
    if !used_up.is_empty() {
        return used_up.into_iter().map(|window| reset_of(&window["resetsAt"])).collect::<Option<Vec<_>>>()?.into_iter().max();
    }
    static TEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[Tt]ry again at (?:([A-Z][a-z]{2}) (\d{1,2})(?:st|nd|rd|th), (\d{4}) )?(\d{1,2}):(\d{2}) ([AP]M)\.").expect("a valid pattern"));
    let found = TEXT.captures(message)?;
    let part = |index: usize| found.get(index).and_then(|part| part.as_str().parse::<u32>().ok());
    let day = match found.get(1) {
        Some(month) => NaiveDate::parse_from_str(&format!("{} {} {}", month.as_str(), part(2)?, part(3)?), "%b %d %Y").ok()?,
        None => Local::now().date_naive(),
    };
    let time = day.and_hms_opt(part(4)? % 12 + if &found[6] == "PM" { 12 } else { 0 }, part(5)?, 0)?;
    // The seconds are left out, so the next minute is the first one past the reset.
    let reset = Local.from_local_datetime(&time).latest()?.with_timezone(&Utc) + TimeDelta::minutes(1);
    (reset > Utc::now()).then(|| iso(reset))
}

/// Whether `text`, an error of Antigravity's, says its quota is used up, and until when.
pub fn antigravity_limit(text: &str) -> Option<Option<String>> {
    static LIMIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\breason"?\s*:\s*"?QUOTA_EXHAUSTED\b|\bError 429, Message: |\bRESOURCE_EXHAUSTED\b"#).expect("a valid pattern"));
    static AT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bquotaResetTimeStamp"?\s*:\s*"?([^\s\]",}]+)"#).expect("a valid pattern"));
    static AFTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:\bquotaResetDelay"?\s*:\s*"?|\bretryDelay"?\s*:\s*"?|\bResets in )((?:\d+(?:\.\d+)?(?:ns|us|µs|ms|h|m|s))+)"#).expect("a valid pattern"));
    static PART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d+(?:\.\d+)?)(ns|us|µs|ms|h|m|s)").expect("a valid pattern"));
    if !LIMIT.is_match(text) {
        return None;
    }
    if let Some(at) = AT.captures(text).and_then(|found| DateTime::parse_from_rfc3339(&found[1]).ok()) {
        return Some(Some(iso(at.with_timezone(&Utc))));
    }
    let millis: f64 = AFTER.captures(text).map_or(0.0, |found| {
        PART.captures_iter(&found[1])
            .map(|part| part[1].parse::<f64>().unwrap_or(0.0) * match &part[2] { "h" => 3_600_000.0, "m" => 60_000.0, "s" => 1000.0, "ms" => 1.0, _ => 0.0 })
            .sum()
    });
    Some((millis >= 1.0).then(|| iso(Utc::now() + TimeDelta::milliseconds(millis as i64))))
}

/// Whether `text`, an error of OMP's, says the vendor's limit is reached: the vendor's words, and
/// until when. Unpaid bills are no limit, since they never reset.
pub fn omp_limit(text: &str) -> Option<(String, Option<String>)> {
    static LIMIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:usage limit|usage_limit_reached|rate_limit_exceeded|rate limit exceeded|quota[ _](?:exceeded|reached|has been exhausted)|too many requests|RESOURCE_EXHAUSTED)\b").expect("a valid pattern"));
    static BILL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:insufficient[ _-]?(?:balance|quota|credits?|account funds)|credit limit exceeded|payment required|account invoice is overdue|billing_(?:error|not_configured)|deactivated_workspace|usage_not_included)\b").expect("a valid pattern"));
    static AFTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+retry-after-ms=(\d+)(?:\.\d+)?$").expect("a valid pattern"));
    static LEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:resets? (?:in|after)|(?:retry|try again) in)\s+~?\s*((?:\d+(?:\.\d+)?\s*(?:milliseconds?|ms|days?|d|hours?|hrs?|h|minutes?|mins?|m|seconds?|secs?|s)\b[\s,]*(?:and\s+)?|\d+(?:\.\d+)?[dhm])+)").expect("a valid pattern"));
    static PART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(\d+(?:\.\d+)?)\s*(milli|ms|[dhms])").expect("a valid pattern"));
    let words = text.split_once("Provider request failed: ")?.1.trim();
    if !LIMIT.is_match(words) || BILL.is_match(words) {
        return None;
    }
    let after = AFTER.captures(words);
    let shown = after.as_ref().map_or(words, |found| &words[..found.get(0).map_or(words.len(), |all| all.start())]);
    let named = after.as_ref().and_then(|found| found[1].parse::<f64>().ok()).filter(|millis| *millis > 0.0);
    let millis = named.or_else(|| {
        let found = LEAD.captures(shown)?;
        Some(PART.captures_iter(&found[1]).map(|part| part[1].parse::<f64>().unwrap_or(0.0) * match part[2].to_ascii_lowercase().as_str() { "d" => 86_400_000.0, "h" => 3_600_000.0, "m" => 60_000.0, "s" => 1000.0, _ => 1.0 }).sum())
    });
    let reset = millis.filter(|millis| *millis >= 1.0).and_then(|millis| Utc::now().checked_add_signed(TimeDelta::try_milliseconds(millis as i64)?)).map(iso);
    // A gateway's answer comes as it was sent: `429 {"error":{"message":…}}`.
    let sent = shown.find('{').and_then(|at| serde_json::from_str::<Value>(&shown[at..]).ok());
    let said = sent.as_ref().and_then(|sent| sent["error"]["message"].as_str()).unwrap_or(shown);
    Some((said.to_owned(), reset))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESET: &str = "2026-01-01T05:00:00.000Z";

    fn run(id: &str, ordinal: u64, ended: &str, of: Value) -> Value {
        json!({ "id": id, "ordinal": ordinal, "status": "failed", "completedAt": ended, "rootNodeId": null, "providerInstanceId": "codex", "usageLimitContinuationOfRunId": of })
    }

    fn error(run: &str, reset: Value) -> Value {
        json!({ "type": "error", "status": "failed", "runId": run, "nodeId": null, "updatedAt": RESET, "ordinal": 1, "failure": { "class": "usage_limit", "message": "Limit", "code": null, "resetAt": reset } })
    }

    fn limited() -> Value {
        json!({ "thread": { "id": "t", "providerInstanceId": "codex" }, "runs": [run("r", 1, "2026-01-01T00:00:00.000Z", Value::Null)], "turnItems": [error("r", json!(RESET))], "runtimeRequests": [] })
    }

    #[test]
    fn a_limited_thread_is_armed_then_goes_on_at_the_reset() {
        let (mut thread, reset) = (limited(), ms(&json!(RESET)).unwrap());
        assert_eq!(step(&thread, false, false, reset - 1), Err(None), "neither setting is on");
        let arm = step(&thread, true, true, reset - 1).unwrap();
        assert_eq!(arm["limitRecovery"], json!({ "runId": "r", "resetAt": RESET, "autoResume": true, "snooze": true }));
        assert_eq!(step(&thread, true, false, reset + MAX_OVERDUE_MS + 1), Err(None), "the app was off for days");
        thread["thread"]["limitRecovery"] = json!({ "runId": "r", "resetAt": RESET, "autoResume": true, "requestId": "q" });
        assert_eq!(step(&thread, false, false, reset - 1), Err(Some(reset)));
        assert_eq!(step(&thread, false, false, reset).unwrap()["usageLimitContinuationOfRunId"], "r");
        thread["thread"]["settledOverride"] = json!("settled");
        assert_eq!(step(&thread, false, false, reset), Err(None));
    }

    #[test]
    fn a_refused_continuation_waits_longer_each_time_then_gives_up() {
        let mut thread = limited();
        let mut waits = Vec::new();
        for n in 1..=4 {
            let of = if n == 1 { "r".to_owned() } else { format!("c{}", n - 1) };
            let id = format!("c{n}");
            thread["runs"].as_array_mut().unwrap().push(run(&id, n + 1, &format!("2026-01-01T0{}:00:00.000Z", 5 + n), json!(of)));
            thread["turnItems"].as_array_mut().unwrap().push(error(&id, Value::Null));
            waits.push(blocked(&thread).unwrap().1);
        }
        assert_eq!(waits, [Some("2026-01-01T06:02:00.000Z".to_owned()), Some("2026-01-01T07:05:00.000Z".to_owned()), Some("2026-01-01T08:15:00.000Z".to_owned()), None]);
    }

    #[test]
    fn resets_are_read_from_what_the_agents_say() {
        let window = |used: u32, at: Value| json!({ "usedPercent": used, "resetsAt": at });
        assert_eq!(codex_reset(&json!({ "primary": window(100, json!(1767243600)), "secondary": window(40, json!(1767900000)) }), "").as_deref(), Some(RESET));
        assert_eq!(codex_reset(&json!({ "primary": window(100, json!(1767243600)), "secondary": window(100, Value::Null) }), ""), None, "one of them never says");
        assert!(codex_reset(&Value::Null, "You've hit your usage limit. Try again at Nov 11th, 2999 3:37 PM.").unwrap().starts_with("2999-11-1"));
        assert_eq!(codex_reset(&Value::Null, "Try again at Nov 11th, 2020 3:37 PM."), None);
        let minutes = |text: &str| omp_limit(text).map(|(said, reset)| (said, reset.map(|at| (ms(&json!(at)).unwrap() - Utc::now().timestamp_millis() + 30_000) / 60_000)));
        let failed = |words: &str| format!("Internal error: Provider request failed: {words}");
        assert_eq!(minutes(&failed("429 The usage limit has been reached retry-after-ms=6480000")), Some(("429 The usage limit has been reached".to_owned(), Some(108))));
        assert_eq!(minutes(&failed("Too many requests. Resets in 2h30m")).unwrap().1, Some(150));
        assert_eq!(minutes(&failed("Quota exceeded, try again in 3 hours, and 5 minutes.")).unwrap().1, Some(185));
        assert_eq!(minutes(&failed("429 rate limit exceeded")).unwrap().1, None);
        assert_eq!(minutes(&failed("429 rate limit exceeded, retry in 500ms")).unwrap().1, Some(0));
        assert_eq!(minutes(&failed("429 usage limit: insufficient_quota")), None);
        assert_eq!(minutes("Agent run failed: disk quota exceeded"), None);
        let gateway = r#"429 {"error":{"code":"quota_exceeded","message":"spend quota for this key is used up; it refills continuously, retry in 180s"}} retry-after-ms=180000"#;
        assert_eq!(minutes(&failed(gateway)), Some(("spend quota for this key is used up; it refills continuously, retry in 180s".to_owned(), Some(3))));
        assert_eq!(minutes(&failed(r#"429 {"error":{"code":"gateway_busy","message":"all accounts are at capacity"}} retry-after-ms=1000"#)), None);
        assert_eq!(antigravity_limit("Error 500, Message: no, Status: INTERNAL"), None);
        assert_eq!(antigravity_limit(r#""reason": "QUOTA_EXHAUSTED", "quotaResetTimeStamp": "2026-01-01T05:00:00Z""#), Some(Some(RESET.to_owned())));
        let soon = antigravity_limit("RESOURCE_EXHAUSTED (code 429): Individual quota reached. Resets in 1h4m2s.").unwrap().unwrap();
        let wait = ms(&json!(soon)).unwrap() - Utc::now().timestamp_millis();
        assert!((3_841_000..=3_842_000).contains(&wait), "{wait}");
    }
}
