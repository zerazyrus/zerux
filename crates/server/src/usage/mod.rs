//! The Usage page: tokens and their cost by day, model and folder, read from the conversations
//! the agents keep themselves. Nothing is read until the user allows it for
//! an instance, and nothing is kept in memory but the last few answers.
//!
//! - [`claude`] and [`codex`]: the usage in their transcripts.
//! - [`rates`]: what models cost, from LiteLLM's list.

mod claude;
mod codex;
mod rates;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use zerux_protocol::Exit;

use crate::threads::now;
use crate::{State, agent, claude as claude_agent, codex as codex_agent, instances, paths};
use rates::{Override, Price, Rates};

/// `USAGE_CONTRACT_VERSION`.
const CONTRACT: u32 = 6;
const HOUR_MS: i64 = 60 * 60 * 1000;
/// A file last written this long before the window may still reach into it, by its time zone.
const SLACK_MS: i64 = 36 * HOUR_MS;
const KEPT_ANSWERS: usize = 8;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Totals {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The part of `cache_write` kept for an hour, which costs more.
    pub cache_write_1h: u64,
    pub output: u64,
    /// Part of `output`.
    pub reasoning: u64,
}

impl Totals {
    fn all(&self) -> u64 {
        self.input + self.cache_read + self.cache_write + self.output
    }

    fn join(&mut self, other: &Totals, with: impl Fn(u64, u64) -> u64) {
        self.input = with(self.input, other.input);
        self.cache_read = with(self.cache_read, other.cache_read);
        self.cache_write = with(self.cache_write, other.cache_write);
        self.cache_write_1h = with(self.cache_write_1h, other.cache_write_1h);
        self.output = with(self.output, other.output);
        self.reasoning = with(self.reasoning, other.reasoning);
    }
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Speed {
    #[default]
    Standard,
    Fast,
    Ultrafast,
}

/// One request to a model.
#[derive(Clone, PartialEq, Debug)]
pub struct Record {
    pub at: i64,
    pub model: String,
    pub session: String,
    pub totals: Totals,
    pub reported_cost: Option<f64>,
    pub speed: Speed,
    /// Copies of one request, in this file or another, share it.
    pub key: Option<String>,
}

fn time(value: &Value) -> Option<i64> {
    DateTime::parse_from_rfc3339(value.as_str()?).ok().map(|time| time.timestamp_millis())
}

/// Reads a transcript's lines as they come.
trait Reader {
    /// A line without any of these has nothing to read.
    fn markers(&self) -> &'static [&'static str];
    fn read(&mut self, line: &Value, found: &mut Vec<Record>);
    /// When each usage that made no sense was written.
    fn malformed(&self) -> &[i64] {
        &[]
    }
}

#[derive(Default)]
struct File {
    records: Vec<Record>,
    malformed: Vec<i64>,
}

fn read_file(path: &Path, driver: &str) -> std::io::Result<File> {
    let file = std::fs::File::open(path)?;
    let source: Box<dyn Read> = if path.extension().is_some_and(|end| end == "zst") {
        Box::new(ruzstd::decoding::StreamingDecoder::new(file).map_err(std::io::Error::other)?)
    } else {
        Box::new(file)
    };
    let mut reader: Box<dyn Reader> = if driver == codex_agent::INSTANCE_ID { Box::new(codex::Reader::default()) } else { Box::new(claude::Reader) };
    let (mut lines, mut line, mut records) = (BufReader::with_capacity(256 * 1024, source), Vec::new(), Vec::new());
    while { line.clear(); lines.read_until(b'\n', &mut line)? } > 0 {
        if reader.markers().iter().any(|marker| memchr::memmem::find(&line, marker.as_bytes()).is_some())
            && let Ok(value) = serde_json::from_slice(&line)
        {
            reader.read(&value, &mut records);
        }
    }
    Ok(File { records, malformed: reader.malformed().to_vec() })
}

/// The transcripts under `folder` written since `since`, with those that could not be looked at.
fn transcripts(folder: &Path, since: i64) -> (Vec<PathBuf>, usize) {
    let (mut found, mut failed, mut next) = (Vec::new(), 0, vec![folder.to_owned()]);
    while let Some(folder) = next.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            failed += 1;
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if kind.is_dir() {
                next.push(path);
            } else if kind.is_file() && path.to_str().is_some_and(|path| path.ends_with(".jsonl") || path.ends_with(".jsonl.zst")) && entry.metadata().is_ok_and(|meta| meta.mtime() * 1000 >= since) {
                found.push(path);
            }
        }
    }
    found.sort();
    (found, failed)
}

/// Reads files on a few threads; the answers keep their order.
fn read_all(files: &[PathBuf], driver: &str) -> Vec<std::io::Result<File>> {
    let workers = std::thread::available_parallelism().map_or(4, |count| count.get().min(4));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done: Mutex<Vec<(usize, std::io::Result<File>)>> = Mutex::default();
    std::thread::scope(|scope| {
        for _ in 0..workers.min(files.len()) {
            scope.spawn(|| {
                while let Some((index, path)) = Some(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).and_then(|index| Some((index, files.get(index)?))) {
                    let read = read_file(path, driver);
                    done.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push((index, read));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner());
    done.sort_by_key(|(index, _)| *index);
    done.into_iter().map(|(_, read)| read).collect()
}

struct Window {
    zone: Tz,
    since: String,
    until: String,
    /// With exact bounds the usage is told by the hour from the first on.
    hours: Option<(i64, i64)>,
}

impl Window {
    fn of(input: &Value) -> Result<Window, String> {
        let text = |key: &str| input[key].as_str().unwrap_or_default().to_owned();
        let (since, until) = (text("sinceDay"), text("untilDay"));
        if since > until {
            return Err(format!("sinceDay '{since}' is after untilDay '{until}'"));
        }
        let mut hours = None;
        if input["resolution"] == "hour" {
            let (Some(from), Some(to)) = (time(&input["sinceTime"]), time(&input["untilTime"])) else {
                return Err("Hourly usage requires valid sinceTime and untilTime instants".to_owned());
            };
            if !(1..=24 * HOUR_MS).contains(&(to - from)) {
                return Err("Hourly usage window must be greater than zero and at most 24 hours".to_owned());
            }
            hours = Some((from, to));
        }
        if time(&json!(format!("{since}T00:00:00Z"))).is_none() {
            return Err(format!("sinceDay '{since}' is not a valid date"));
        }
        Ok(Window { zone: text("timeZone").parse().unwrap_or(Tz::UTC), since, until, hours })
    }

    fn start(&self) -> i64 {
        self.hours.map(|(from, _)| from).or_else(|| time(&json!(format!("{}T00:00:00Z", self.since)))).unwrap_or(0)
    }

    /// The day of a time in the window, and its hour when told by the hour.
    fn place(&self, at: i64) -> Option<(String, Option<i64>)> {
        let day = DateTime::<Utc>::from_timestamp_millis(at)?.with_timezone(&self.zone).format("%Y-%m-%d").to_string();
        match self.hours {
            Some((from, to)) => (from..to).contains(&at).then(|| (day, Some(from + (at - from) / HOUR_MS * HOUR_MS))),
            None => (day >= self.since && day <= self.until).then_some((day, None)),
        }
    }
}

#[derive(Default)]
struct Bucket {
    totals: Totals,
    price: Price,
    split: bool,
    fast: f64,
    ultrafast: f64,
    priced_cache_reads: u64,
    records: u64,
    unpriced: u64,
    unpriced_tokens: u64,
    reported: u64,
    sessions: HashSet<String>,
}

impl Bucket {
    fn add(&mut self, record: &Record, price: Option<Price>) {
        self.totals.join(&record.totals, |a, b| a + b);
        self.records += 1;
        let Some(price) = price else {
            self.unpriced += 1;
            self.unpriced_tokens += record.totals.all();
            return;
        };
        match record.speed {
            Speed::Fast => self.fast += price.cost,
            Speed::Ultrafast => self.ultrafast += price.cost,
            Speed::Standard => {}
        }
        self.reported += u64::from(price.reported);
        self.split |= price.parts.is_some();
        if price.savings.is_some() {
            self.priced_cache_reads += record.totals.cache_read;
        }
        self.price.add(&price);
    }

    fn told(&self) -> Map<String, Value> {
        let usd = |value: f64| (value * 1e6).round() / 1e6;
        let source = if self.unpriced == self.records { "unpriced" } else if self.reported == self.records { "providerReported" } else { "modelPriced" };
        let totals = &self.totals;
        let mut told = json!({
            "totals": { "uncachedInputTokens": totals.input, "cachedInputTokens": totals.cache_read, "cacheCreationTokens": totals.cache_write, "outputTokens": totals.output, "reasoningTokens": totals.reasoning },
            "costUsd": self.price.cost, "cacheSavingsUsd": self.price.savings.unwrap_or(0.0), "costSource": source, "records": self.records,
            "unpricedRecords": self.unpriced, "unpricedTokens": self.unpriced_tokens, "sessions": self.sessions.len(),
        });
        let Value::Object(told) = &mut told else { return Map::new() };
        if totals.cache_read > 0 {
            told.insert("pricedCachedInputTokens".into(), json!(self.priced_cache_reads));
        }
        if let Some([input, read, write, output]) = self.price.parts.filter(|_| self.split) {
            told.insert("categoryCostUsd".into(), json!({ "input": usd(input), "cacheRead": usd(read), "cacheWrite": usd(write), "output": usd(output) }));
        }
        for (key, value) in [("fastCostUsd", self.fast), ("ultrafastCostUsd", self.ultrafast), ("speedPremiumUsd", self.price.premium)] {
            if usd(value) != 0.0 {
                told.insert(key.into(), json!(usd(value)));
            }
        }
        std::mem::take(told)
    }
}

/// Follows names the user mapped onto others; one that leads back to itself stays.
fn renamed<'a>(aliases: &'a Value, model: &'a str) -> &'a str {
    let (mut name, mut seen) = (model, HashSet::new());
    while let Some(next) = aliases[name].as_str() {
        if !seen.insert(name) {
            return model;
        }
        name = next;
    }
    name
}

fn is_kept(filter: &Value, provider: &str, model: &str) -> bool {
    let matches = |list: &Value| list.as_array().map(|list| list.iter().any(|one| one["model"] == model && (one["provider"].is_null() || one["provider"] == provider)));
    matches(&filter["include"]).unwrap_or(true) && !matches(&filter["exclude"]).unwrap_or(false)
}

/// Selectors in one order, as the client compares the filter it gets back.
fn canonical(filter: &Value) -> Option<Value> {
    let sorted = |key: &str| filter[key].as_array().map(|list| list.iter().map(|one| (json!([one["provider"], one["model"]]).to_string(), one.clone())).collect::<BTreeMap<_, _>>().into_values().collect::<Vec<_>>());
    let (include, exclude) = (sorted("include"), sorted("exclude").filter(|list| !list.is_empty()));
    let kept: Map<String, Value> = [("include", include), ("exclude", exclude)].into_iter().filter_map(|(key, list)| Some((key.to_owned(), json!(list?)))).collect();
    (!kept.is_empty()).then_some(Value::Object(kept))
}

/// Where an instance keeps its conversations.
struct Source {
    provider: &'static str,
    driver: &'static str,
    folder: PathBuf,
    folders: Vec<PathBuf>,
}

async fn source(state: &State, id: &str, driver: &'static str) -> Source {
    let home = instances::home(state, id, driver).await;
    if driver == codex_agent::INSTANCE_ID {
        Source { provider: "codex", driver, folder: home.join("sessions"), folders: vec![home.join("sessions"), home.join("archived_sessions")] }
    } else {
        Source { provider: "claude", driver, folder: home.join("projects"), folders: vec![home.join("projects")] }
    }
}

/// The folders the user allows to read, and what to ask for the others.
async fn sources(state: &State) -> (Vec<Source>, Vec<Value>) {
    let (mut allowed, mut requests, mut seen) = (Vec::new(), Vec::new(), HashSet::new());
    for (id, driver) in instances::all(state).into_iter().filter(|(_, driver)| [codex_agent::INSTANCE_ID, claude_agent::INSTANCE_ID].contains(driver)) {
        if !agent::enabled(state, &id) {
            continue;
        }
        let access = agent::instance(state, &id)["usageAccess"].clone();
        let mut source = source(state, &id, driver).await;
        if access == "allowed" {
            source.folder = std::fs::canonicalize(&source.folder).unwrap_or(source.folder);
            if seen.insert(source.folder.clone()) {
                allowed.push(source);
            }
        } else if access.is_null() {
            requests.push(json!({ "instanceId": id, "driver": driver, "provider": source.provider, "paths": source.folders.iter().map(|folder| paths::text(folder)).collect::<Vec<_>>() }));
        }
    }
    (allowed, requests)
}

/// Reads and adds up everything; what it met of unlisted models is for the caller to look up.
fn scan(sources: &[Source], window: &Window, filter: &Value, aliases: &Value, overrides: &Value, rates: &Rates, host: &str) -> (Vec<Value>, Vec<Value>, BTreeSet<String>) {
    let (mut told, mut buckets, mut unlisted) = (Vec::new(), BTreeMap::<(String, Option<i64>, &str, String, String), Bucket>::new(), BTreeSet::new());
    let overrides: HashMap<&str, Override> = overrides.as_object().into_iter().flatten().filter_map(|(model, price)| Some((model.trim(), Override::of(price)?))).collect();
    // By request, over all files: a resumed conversation carries copies of what came before.
    let mut requests: HashMap<String, usize> = HashMap::new();
    let mut held: Vec<(Record, &str, String)> = Vec::new();
    for source in sources {
        let folder = paths::text(&source.folder);
        let (mut files, mut failed, mut names) = (Vec::new(), 0, HashSet::new());
        for root in source.folders.iter().filter(|root| root.is_dir()) {
            let (found, unread) = transcripts(root, window.start() - SLACK_MS);
            // One that moved to the archive meanwhile is the same conversation.
            files.extend(found.into_iter().filter(|path| source.driver != codex_agent::INSTANCE_ID || names.insert(path.file_name().unwrap_or_default().to_string_lossy().trim_end_matches(".zst").to_owned())));
            failed += unread;
        }
        let (mut scanned, mut malformed, mut sessions) = (0, 0, HashSet::new());
        for file in read_all(&files, source.driver) {
            let Ok(file) = file else {
                failed += 1;
                continue;
            };
            scanned += 1;
            malformed += file.malformed.iter().filter(|at| window.place(**at).is_some()).count();
            for mut record in file.records {
                if !is_kept(filter, source.provider, record.model.trim()) {
                    continue;
                }
                if let Some(first) = record.key.as_ref().and_then(|key| requests.get(key)) {
                    let first = &mut held[*first].0;
                    // Parts of one answer tell how far it was; the furthest counts.
                    first.totals.join(&record.totals, u64::max);
                    first.reported_cost = first.reported_cost.into_iter().chain(record.reported_cost).reduce(f64::max);
                    continue;
                }
                if window.place(record.at).is_some() && !record.session.is_empty() {
                    sessions.insert(record.session.clone());
                }
                record.model = renamed(aliases, &record.model).to_owned();
                if let Some(key) = record.key.take() {
                    requests.insert(key, held.len());
                }
                held.push((record, source.provider, folder.clone()));
            }
        }
        let exists = source.folder.is_dir();
        let status = if !exists && scanned == 0 { "missing" } else if failed > 0 { "partial" } else { "ok" };
        let volume = std::fs::metadata(&source.folder).map(|meta| format!("{}:{}", meta.dev(), meta.ino())).unwrap_or_default();
        told.push(json!({
            "fingerprint": { "hostId": host, "provider": source.provider, "resolvedHomePath": folder, "volumeId": volume },
            "status": status, "scannedFiles": scanned, "skippedFiles": failed, "malformedRecords": malformed, "distinctSessions": sessions.len(),
            "message": if failed > 0 { json!("Some transcripts could not be read.") } else { Value::Null },
        }));
    }
    for (record, provider, folder) in held {
        let Some((day, hour)) = window.place(record.at) else { continue };
        let price = rates.price(&record, overrides.get(record.model.trim()));
        if price.is_none() && rates::is_priceable(&record.model) {
            unlisted.insert(record.model.clone());
        }
        let bucket = buckets.entry((day, hour, provider, record.model.clone(), folder)).or_default();
        bucket.add(&record, price);
        if !record.session.is_empty() {
            bucket.sessions.insert(record.session);
        }
    }
    let buckets = buckets.into_iter().map(|((day, hour, provider, model, folder), bucket)| {
        let mut told = bucket.told();
        if let Some(hour) = hour.and_then(DateTime::<Utc>::from_timestamp_millis) {
            told.insert("hourStart".into(), json!(crate::auth::iso(hour)));
        }
        told.extend([("day".to_owned(), json!(day)), ("provider".to_owned(), json!(provider)), ("model".to_owned(), json!(model)), ("sourcePath".to_owned(), json!(folder))]);
        Value::Object(told)
    });
    (buckets.collect(), told, unlisted)
}

struct Answer {
    asked: String,
    at: Instant,
    summary: Value,
}

#[derive(Default)]
pub struct Usage {
    /// One read at a time; the last answers, newest last.
    answers: tokio::sync::Mutex<VecDeque<Answer>>,
    rates: rates::Source,
}

impl Usage {
    async fn summary(&self, state: &Arc<State>, input: &Value) -> Result<Value, String> {
        let window = Arc::new(Window::of(input)?);
        let settings = state.settings.full();
        let filter = canonical(&input["modelFilter"]);
        let own = |key: &str| settings.get(key).cloned().unwrap_or_default();
        let (aliases, overrides) = (own("usageModelAliases"), own("usagePriceOverrides"));
        let asked = json!([input["timeZone"], input["sinceDay"], input["untilDay"], input["resolution"], input["sinceTime"], input["untilTime"], filter, aliases, overrides, own("providerInstances")]).to_string();
        let mut answers = self.answers.lock().await;
        // Someone waiting beside another's read takes its answer.
        let fresh = Duration::from_millis(input["maxStaleMs"].as_u64().unwrap_or(0));
        if input["awaitRefresh"] != true
            && let Some(answer) = answers.iter().find(|answer| answer.asked == asked && answer.at.elapsed() < fresh)
        {
            return Ok(answer.summary.clone());
        }
        let started = Instant::now();
        let (sources, requests) = sources(state).await;
        let sources = Arc::new(sources);
        // Nothing is fetched before there is usage to price.
        let mut rates = if sources.is_empty() { self.rates.saved(state).await } else { self.rates.load(state, false).await };
        let mut retried = false;
        let (buckets, told) = loop {
            let (sources, window, filter, aliases, overrides, priced, host) =
                (Arc::clone(&sources), Arc::clone(&window), filter.clone().unwrap_or_default(), aliases.clone(), overrides.clone(), Arc::clone(&rates), state.environment.id.clone());
            let read = tokio::task::spawn_blocking(move || scan(&sources, &window, &filter, &aliases, &overrides, &priced, &host));
            let (buckets, told, unlisted) = read.await.map_err(|error| error.to_string())?;
            // A model newer than the list: look once more.
            if retried || !self.rates.wants(&unlisted) {
                break (buckets, told);
            }
            rates = self.rates.load(state, true).await;
            retried = true;
        };
        let digest = Sha256::digest(json!([CONTRACT, asked, buckets]).to_string());
        let mut summary = json!({
            "contractVersion": CONTRACT, "readAt": now(), "timeZone": input["timeZone"], "sinceDay": input["sinceDay"], "untilDay": input["untilDay"],
            "buckets": buckets, "sources": told, "pricing": rates.told(), "scanDurationMs": started.elapsed().as_millis() as u64,
            "accessRequests": requests, "revision": URL_SAFE_NO_PAD.encode(digest),
        });
        if let Some(filter) = filter {
            summary["modelFilter"] = filter;
        }
        answers.retain(|answer| answer.asked != asked);
        if answers.len() == KEPT_ANSWERS {
            answers.pop_front();
        }
        answers.push_back(Answer { asked, at: Instant::now(), summary: summary.clone() });
        Ok(summary)
    }
}

/// `server.getUsageSummary` and `server.refreshUsageRates`.
pub async fn command(state: &Arc<State>, tag: &str, payload: &Value) -> Exit {
    if tag == "server.refreshUsageRates" {
        return Exit::Success { value: state.usage.rates.load(state, true).await.told() };
    }
    match state.usage.summary(state, payload).await {
        Ok(mut summary) => {
            if summary["revision"] == payload["ifRevision"] {
                summary["buckets"] = json!([]);
                summary["notModified"] = json!(true);
            }
            Exit::Success { value: summary }
        }
        Err(detail) => Exit::fail(json!({ "_tag": "UsageReadError", "reason": "invalidWindow", "detail": detail })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_count_once_and_days_follow_the_zone() {
        let dir = tempfile::tempdir().unwrap();
        let line = |id: &str, at: &str, output: u64| {
            json!({ "type": "assistant", "timestamp": at, "sessionId": "s", "requestId": "r", "message": { "id": id, "model": "claude-x", "usage": { "input_tokens": 10, "cache_read_input_tokens": 100, "output_tokens": output } } }).to_string()
        };
        // The answer as it grew, and its copy in a resumed conversation.
        std::fs::write(dir.path().join("a.jsonl"), [line("1", "2026-01-02T18:00:00Z", 5), line("1", "2026-01-02T18:00:01Z", 50)].join("\n")).unwrap();
        std::fs::write(dir.path().join("b.jsonl"), [line("1", "2026-01-02T18:00:00Z", 5), line("2", "2026-01-05T18:00:00Z", 5)].join("\n")).unwrap();
        let sources = [Source { provider: "claude", driver: claude_agent::INSTANCE_ID, folder: dir.path().into(), folders: vec![dir.path().into()] }];
        let rates = Rates::of(0, json!({ "claude-x": { "input_cost_per_token": 0.01, "output_cost_per_token": 0.1, "cache_read_input_token_cost": 0.001 } }), "fresh");
        let ask = |more: Value| {
            let mut input = json!({ "timeZone": "Asia/Ho_Chi_Minh", "sinceDay": "2026-01-03", "untilDay": "2026-01-04" });
            input.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            scan(&sources, &Window::of(&input).unwrap(), &input["modelFilter"], &json!({}), &json!({}), &rates, "h")
        };
        let (buckets, told, _) = ask(json!({}));
        assert_eq!(buckets.len(), 1, "{buckets:?}");
        assert_eq!((buckets[0]["day"].as_str(), buckets[0]["totals"]["outputTokens"].as_u64(), buckets[0]["records"].as_u64()), (Some("2026-01-03"), Some(50), Some(1)));
        assert!((buckets[0]["costUsd"].as_f64().unwrap() - 5.2).abs() < 1e-9, "{}", buckets[0]);
        assert!((buckets[0]["cacheSavingsUsd"].as_f64().unwrap() - 0.9).abs() < 1e-9);
        assert_eq!((told[0]["scannedFiles"].as_u64(), told[0]["distinctSessions"].as_u64()), (Some(2), Some(1)));
        assert!(ask(json!({ "modelFilter": { "exclude": [{ "model": "claude-x" }] } })).0.is_empty());
        let (hours, _, _) = ask(json!({ "resolution": "hour", "sinceTime": "2026-01-02T17:30:00Z", "untilTime": "2026-01-02T20:30:00Z" }));
        assert_eq!(hours[0]["hourStart"], "2026-01-02T17:30:00.000Z");
    }

    #[test]
    fn a_circle_of_names_changes_nothing() {
        let aliases = json!({ "a": "b", "b": "c", "x": "y", "y": "x" });
        assert_eq!((renamed(&aliases, "a"), renamed(&aliases, "x"), renamed(&aliases, "z")), ("c", "x", "z"));
    }
}
