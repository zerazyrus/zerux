//! The Diagnostics page: the processes Zerux started, what they used over the last hour, and
//! stopping one. A sample is taken every
//! few seconds while a window is open and every minute otherwise.

use std::collections::{HashMap, VecDeque};
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::Utc;
use serde_json::{Value, json};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use zerux_protocol::Exit;

use crate::{State, process};
use crate::auth::iso;

const IN_USE: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_secs(60);
const KEPT_MS: i64 = 60 * 60 * 1000;
const TOP: usize = 30;

/// A process number is used again after its process ends; with the start time it is one process.
type Key = (u32, u64);

#[derive(Clone)]
struct Process {
    key: Key,
    parent: u32,
    name: String,
    status: String,
    depth: usize,
    /// Of one core.
    cpu_percent: f64,
    cpu_ms: u64,
    bytes: u64,
    run_seconds: u64,
}

struct Sample {
    at: i64,
    processes: Vec<Process>,
}

pub struct Diagnostics {
    system: Mutex<System>,
    samples: Mutex<VecDeque<Sample>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn time(ms: i64) -> Value {
    json!(chrono::DateTime::from_timestamp_millis(ms).map(iso))
}

fn elapsed(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

/// The processes under `root`, each after its parent, with how deep it is.
fn tree(parents: &HashMap<u32, u32>, root: u32) -> Vec<(u32, usize)> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, parent) in parents.iter().filter(|(pid, parent)| pid != parent) {
        children.entry(*parent).or_default().push(*pid);
    }
    let (mut found, mut next) = (Vec::new(), vec![(root, 0)]);
    while let Some((pid, depth)) = next.pop() {
        found.push((pid, depth));
        let mut below = children.remove(&pid).unwrap_or_default();
        below.sort_unstable_by(|a, b| b.cmp(a));
        next.extend(below.into_iter().map(|child| (child, depth + 1)));
    }
    found
}

impl Diagnostics {
    pub fn new() -> Result<Diagnostics, sysinfo::Error> {
        Ok(Diagnostics { system: Mutex::new(System::new()?), samples: Mutex::default() })
    }

    /// Looks at the server and what it started; the server itself comes first.
    fn sample(&self) -> Vec<Process> {
        let mut system = lock(&self.system);
        // The table of all processes tells which are ours; only those are read in full.
        system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().without_tasks());
        let parents: HashMap<u32, u32> = system.processes().iter().filter_map(|(pid, process)| Some((pid.as_u32(), process.parent()?.as_u32()))).collect();
        let ours = tree(&parents, std::process::id());
        let pids: Vec<sysinfo::Pid> = ours.iter().map(|(pid, _)| sysinfo::Pid::from_u32(*pid)).collect();
        let what = ProcessRefreshKind::nothing().with_cpu().with_memory().with_cmd(UpdateKind::OnlyIfNotSet).without_tasks();
        system.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), true, what);
        let processes: Vec<Process> = ours
            .iter()
            .filter_map(|(pid, depth)| {
                let process = system.process(sysinfo::Pid::from_u32(*pid))?;
                // Arguments can hold secrets, so only the program is named, and what it runs.
                let mut words = process.cmd().iter().map(|word| word.to_string_lossy());
                let program = words.next().map(|word| base_name(&word)).filter(|name| !name.is_empty()).unwrap_or_else(|| process.name().to_string_lossy().into_owned());
                let script = words.next().filter(|word| word.starts_with('/') && !word.contains(char::is_whitespace)).map(|word| format!(" {}", base_name(&word)));
                Some(Process {
                    key: (*pid, process.start_time() * 1000),
                    parent: process.parent().map_or(0, |parent| parent.as_u32()),
                    name: format!("{program}{}", script.unwrap_or_default()),
                    status: process.status().to_string(),
                    depth: *depth,
                    cpu_percent: f64::from(process.cpu_usage()),
                    cpu_ms: process.accumulated_cpu_time(),
                    bytes: process.memory(),
                    run_seconds: process.run_time(),
                })
            })
            .collect();
        drop(system);
        let at = Utc::now().timestamp_millis();
        let mut samples = lock(&self.samples);
        samples.push_back(Sample { at, processes: processes.clone() });
        while samples.front().is_some_and(|sample| sample.at < at - KEPT_MS) {
            samples.pop_front();
        }
        processes
    }

    fn current(&self) -> Value {
        let mut processes = self.sample();
        // The server is not one the user stops here.
        processes.retain(|process| process.depth > 0);
        let children = |pid: u32| processes.iter().filter(|p| p.parent == pid).map(|p| p.key.0).collect::<Vec<_>>();
        json!({
            "serverPid": std::process::id(),
            "readAt": time(Utc::now().timestamp_millis()),
            "processCount": processes.len(),
            "totalRssBytes": processes.iter().map(|p| p.bytes).sum::<u64>(),
            "totalCpuPercent": processes.iter().map(|p| p.cpu_percent).sum::<f64>(),
            "processes": processes.iter().map(|p| json!({
                "pid": p.key.0, "startTimeMs": p.key.1, "ppid": p.parent, "pgid": { "_tag": "None" }, "status": p.status, "cpuPercent": p.cpu_percent, "rssBytes": p.bytes,
                "elapsed": elapsed(p.run_seconds), "command": p.name, "name": p.name, "depth": p.depth - 1, "childPids": children(p.key.0),
            })).collect::<Vec<_>>(),
            "error": { "_tag": "None" },
        })
    }

    fn history(&self, window_ms: i64, bucket_ms: i64, interval: Duration) -> Value {
        self.sample();
        let samples = lock(&self.samples);
        let now = samples.back().map_or(0, |sample| sample.at);
        let seen: Vec<&Sample> = samples.iter().filter(|sample| sample.at > now - window_ms).collect();
        let mut buckets: Vec<Value> = Vec::new();
        let mut start = (now - window_ms).div_euclid(bucket_ms) * bucket_ms;
        while start <= now {
            let inside: Vec<(f64, u64, usize)> = seen
                .iter()
                .filter(|sample| (start..start + bucket_ms).contains(&sample.at))
                .map(|sample| (sample.processes.iter().map(|p| p.cpu_percent).sum(), sample.processes.iter().map(|p| p.bytes).sum(), sample.processes.len()))
                .collect();
            if !inside.is_empty() {
                buckets.push(json!({
                    "startedAt": time(start), "endedAt": time(start + bucket_ms),
                    "avgCpuPercent": inside.iter().map(|s| s.0).sum::<f64>() / inside.len() as f64, "maxCpuPercent": inside.iter().map(|s| s.0).fold(0.0, f64::max),
                    "maxRssBytes": inside.iter().map(|s| s.1).max(), "maxProcessCount": inside.iter().map(|s| s.2).max(),
                }));
            }
            start += bucket_ms;
        }
        let mut of_process: HashMap<Key, Vec<(i64, &Process)>> = HashMap::new();
        for sample in &seen {
            for process in &sample.processes {
                of_process.entry(process.key).or_default().push((sample.at, process));
            }
        }
        let mut total = 0.0;
        let mut top: Vec<(f64, Value)> = of_process
            .into_values()
            .map(|seen| {
                let (first, last) = (seen[0], seen[seen.len() - 1]);
                // One that started within the window used all its time in it.
                let before = if first.1.key.1 as i64 > now - window_ms { 0 } else { first.1.cpu_ms };
                let seconds = last.1.cpu_ms.saturating_sub(before) as f64 / 1000.0;
                total += seconds;
                let running = last.0 == now;
                (seconds, json!({
                    "processKey": format!("{}:{}", last.1.key.0, last.1.key.1), "pid": last.1.key.0, "ppid": last.1.parent, "command": last.1.name, "name": last.1.name,
                    "depth": last.1.depth, "isServerRoot": last.1.depth == 0, "firstSeenAt": time(first.0), "lastSeenAt": time(last.0),
                    "currentCpuPercent": if running { last.1.cpu_percent } else { 0.0 }, "avgCpuPercent": seen.iter().map(|s| s.1.cpu_percent).sum::<f64>() / seen.len() as f64,
                    "maxCpuPercent": seen.iter().map(|s| s.1.cpu_percent).fold(0.0, f64::max), "cpuSecondsApprox": seconds,
                    "currentRssBytes": if running { last.1.bytes } else { 0 }, "maxRssBytes": seen.iter().map(|s| s.1.bytes).max(), "sampleCount": seen.len(),
                }))
            })
            .collect();
        top.sort_by(|a, b| b.0.total_cmp(&a.0));
        top.truncate(TOP);
        json!({
            "readAt": time(now), "windowMs": window_ms, "bucketMs": bucket_ms, "sampleIntervalMs": interval.as_millis() as u64, "retainedSampleCount": seen.len(),
            "totalCpuSecondsApprox": total, "buckets": buckets, "topProcesses": top.into_iter().map(|(_, process)| process).collect::<Vec<_>>(), "error": { "_tag": "None" },
        })
    }

    /// How busy the machine is. CPU use is the time since the last look, so the first has none.
    fn host(&self, data_dir: &Path) -> Value {
        let mut system = lock(&self.system);
        let looked_before = !system.cpus().is_empty();
        system.refresh_cpu_usage();
        system.refresh_memory();
        let mut host = json!({
            "sampledAt": Utc::now().timestamp_millis(), "cpuCount": system.cpus().len(),
            "cpuUtilization": looked_before.then(|| f64::from(system.global_cpu_usage() / 100.0).clamp(0.0, 1.0)),
            "availableMemoryBytes": system.available_memory(), "totalMemoryBytes": system.total_memory(),
        });
        if let Some((free, total)) = disk_space(data_dir) {
            host["diskFreeBytes"] = json!(free);
            host["diskTotalBytes"] = json!(total);
        }
        host
    }

    /// Why the process was not signalled, if so.
    fn signal(&self, pid: u64, start: u64, name: &str) -> Option<String> {
        if pid == u64::from(std::process::id()) {
            return Some("Refusing to signal the Zerux server process.".to_owned());
        }
        let found = self.sample().into_iter().any(|p| (u64::from(p.key.0), p.key.1) == (pid, start));
        if !found {
            return Some(format!("Process {pid} no longer matches the selected process identity."));
        }
        let number = if name == "SIGKILL" { libc::SIGKILL } else { libc::SIGINT };
        process::signal(pid as u32, number).err().map(|error| error.to_string())
    }
}

/// Free and total bytes of the volume `path` is on.
fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` ends in a NUL and `stats` is written whole when the call returns 0.
    let stats = unsafe { (libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) == 0).then(|| stats.assume_init()) }?;
    #[allow(clippy::unnecessary_cast)] // Other widths on Linux.
    let bytes = |blocks: u64| blocks * stats.f_frsize as u64;
    Some((bytes(stats.f_bavail.into()), bytes(stats.f_blocks.into())))
}

fn base_name(path: &str) -> String {
    path.trim_start_matches('-').rsplit('/').next().unwrap_or_default().to_owned()
}

fn interval(state: &State) -> Duration {
    if state.providers.activity.has_window() { IN_USE } else { QUIET }
}

pub async fn serve(state: Arc<State>) {
    loop {
        tokio::time::sleep(interval(&state)).await;
        let sampled = Arc::clone(&state);
        let _ = tokio::task::spawn_blocking(move || sampled.diagnostics.sample()).await;
    }
}

/// `server.getHostResources`, `server.getProcessDiagnostics`, `server.getProcessResourceHistory` and `server.signalProcess`.
pub async fn command(state: &Arc<State>, tag: &str, payload: &Value) -> Exit {
    let (state, tag, payload) = (Arc::clone(state), tag.to_owned(), payload.clone());
    let done = tokio::task::spawn_blocking(move || match tag.as_str() {
        "server.getHostResources" => state.diagnostics.host(&state.options.data_dir),
        "server.getProcessDiagnostics" => state.diagnostics.current(),
        "server.getProcessResourceHistory" => {
            let window = payload["windowMs"].as_i64().unwrap_or(0).clamp(1000, KEPT_MS);
            // At most a bucket for each kept sample.
            let bucket = payload["bucketMs"].as_i64().unwrap_or(0).clamp(1000.max(window / 360), window);
            state.diagnostics.history(window, bucket, interval(&state))
        }
        _ => {
            let failed = state.diagnostics.signal(payload["pid"].as_u64().unwrap_or(0), payload["startTimeMs"].as_u64().unwrap_or(0), payload["signal"].as_str().unwrap_or_default());
            json!({ "pid": payload["pid"], "signal": payload["signal"], "signaled": failed.is_none(), "message": failed.map_or(json!({ "_tag": "None" }), |why| json!({ "_tag": "Some", "value": why })) })
        }
    });
    match done.await {
        Ok(value) => Exit::Success { value },
        Err(error) => Exit::die(format!("Diagnostics failed: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_lists_children_after_their_parent() {
        let parents = HashMap::from([(1, 0), (5, 1), (6, 1), (7, 5), (9, 2), (0, 0)]);
        assert_eq!(tree(&parents, 1), [(1, 0), (5, 1), (7, 2), (6, 1)]);
    }

    #[test]
    fn the_machine_has_memory_and_a_disk() {
        let diagnostics = Diagnostics::new().unwrap();
        let first = diagnostics.host(Path::new("/tmp"));
        assert!(first["cpuUtilization"].is_null());
        assert!(zerux_protocol::schema::check("server.getHostResources", zerux_protocol::schema::Part::Success, &first).is_empty(), "{first}");
        for (free, total) in [("availableMemoryBytes", "totalMemoryBytes"), ("diskFreeBytes", "diskTotalBytes")] {
            assert!(first[free].as_u64() > Some(0) && first[free].as_u64() <= first[total].as_u64(), "{first}");
        }
        assert!(diagnostics.host(Path::new("/tmp"))["cpuUtilization"].is_number());
    }

    #[test]
    fn a_started_process_is_seen_and_stopped() {
        let diagnostics = Diagnostics::new().unwrap();
        let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let found = diagnostics.current();
        let row = found["processes"].as_array().unwrap().iter().find(|p| p["pid"] == child.id()).expect("the child is listed").clone();
        assert_eq!((row["name"].as_str(), row["depth"].as_u64()), (Some("sleep"), Some(0)));
        let start = row["startTimeMs"].as_u64().unwrap();
        assert!(diagnostics.signal(child.id().into(), start + 1000, "SIGKILL").is_some(), "another process of that number");
        assert!(diagnostics.signal(std::process::id().into(), 0, "SIGKILL").is_some());
        assert_eq!(diagnostics.signal(child.id().into(), start, "SIGKILL"), None);
        child.wait().unwrap();
        let history = diagnostics.history(60_000, 30_000, IN_USE);
        assert!(history["topProcesses"].as_array().unwrap().iter().any(|p| p["pid"] == child.id()));
        assert!(history["buckets"][0]["maxRssBytes"].as_u64().unwrap() > 0);
    }
}
