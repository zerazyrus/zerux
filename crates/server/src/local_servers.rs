//! The web servers running on this computer that a thread started, from its terminals or its agent,
//! and stopping them. Only listeners a thread owns are listed, plus the project's configured
//! addresses that answer with a page.

use std::collections::{HashMap, HashSet};
#[cfg(unix)]
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;
use zerux_protocol::Exit;

use crate::State;
use crate::process::{self, Signal};
use crate::rpc::Reply;
use crate::threads::now;

/// Set on each agent process to its thread. What the agent starts inherits it, so a server stays
/// the thread's after the shell that started it has gone.
pub const THREAD_ENV: &str = "ZERUX_THREAD_ID";
const POLL: Duration = Duration::from_secs(3);
/// Viewers polling at the same time share a scan.
const FRESH: Duration = Duration::from_secs(2);
#[cfg(unix)]
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const PAGE_TIMEOUT: Duration = Duration::from_secs(1);
/// A configured address is asked again after this long.
const PAGE_FRESH: Duration = Duration::from_secs(15);
const MAX_CONFIGURED: usize = 32;
const STOP_GRACE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy)]
struct Process {
    parent: i32,
    group: i32,
}

#[derive(Default)]
struct Scan {
    at: Option<Instant>,
    servers: Vec<Value>,
    /// Agents ran, or their servers were still up, when this was taken.
    agents: bool,
    /// Agent thread of each listener already looked at. A process keeps its environment.
    threads: HashMap<i32, Option<String>>,
}

#[derive(Default)]
pub struct LocalServers {
    scan: tokio::sync::Mutex<Scan>,
    /// Whether a configured address answered with a page, and when it was asked.
    pages: Mutex<HashMap<String, (Instant, bool)>>,
}

#[cfg(unix)]
async fn output(program: &str, args: &[&str]) -> Option<String> {
    let child = crate::process::background(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true).output();
    let out = tokio::time::timeout(COMMAND_TIMEOUT, child).await.ok()?.ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(target_os = "macos")]
fn port_of(name: &str) -> Option<u16> {
    let (host, port) = name.split(' ').next()?.rsplit_once(':')?;
    ["*", "localhost", "127.0.0.1", "0.0.0.0", "::1", "[::1]", "[::]"].contains(&host).then(|| port.parse().ok()).flatten().filter(|p| *p > 0)
}

/// Each loopback listener in `lsof -F pcn` output: port, process and its name.
#[cfg(target_os = "macos")]
fn parse_listeners(text: &str) -> Vec<(u16, i32, String)> {
    let mut found = Vec::new();
    let (mut pid, mut name) = (0, String::new());
    for line in text.lines() {
        match line.split_at_checked(1) {
            Some(("p", value)) => pid = value.parse().unwrap_or(0),
            Some(("c", value)) => name = value.trim().to_owned(),
            Some(("n", value)) if pid > 0 => found.extend(port_of(value).map(|port| (port, pid, name.clone()))),
            _ => {}
        }
    }
    found
}

#[cfg(target_os = "macos")]
async fn listeners() -> Option<Vec<(u16, i32, String)>> {
    // macOS lsof closes every descriptor up to the limit it inherits, so the limit is lowered.
    output("/bin/sh", &["-c", "ulimit -n 256 2>/dev/null; exec lsof -nP -iTCP -sTCP:LISTEN -F pcn"]).await.map(|text| parse_listeners(&text))
}

/// Each loopback listener: port, process and its name.
#[cfg(not(target_os = "macos"))]
async fn listeners() -> Option<Vec<(u16, i32, String)>> {
    use listeners::{Protocol, SocketState};
    let all = tokio::task::spawn_blocking(|| listeners::get_all().ok()).await.ok()??;
    let local = |found: &listeners::Listener| {
        let ip = found.socket.ip();
        found.protocol == Protocol::TCP && found.state == SocketState::Listen && (ip.is_loopback() || ip.is_unspecified())
    };
    Some(all.into_iter().filter(local).map(|found| (found.socket.port(), found.process.pid as i32, found.process.name)).collect())
}

/// `ps -o pid=,ppid=,pgid=` output.
#[cfg(unix)]
fn parse_processes(text: &str) -> HashMap<i32, Process> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace().map(|field| field.parse::<i32>().ok());
            Some((fields.next()??, Process { parent: fields.next()??, group: fields.next()?? }))
        })
        .collect()
}

#[cfg(unix)]
async fn processes() -> Option<HashMap<i32, Process>> {
    output("ps", &["-A", "-o", "pid=,ppid=,pgid="]).await.map(|text| parse_processes(&text)).filter(|table| !table.is_empty())
}

/// Windows has no groups: a process counts as its own, but one behind the `cmd.exe` that this
/// server started for it, as an agent installed by npm is, belongs to that.
#[cfg(windows)]
async fn processes() -> Option<HashMap<i32, Process>> {
    let running = tokio::task::spawn_blocking(crate::process::running).await.ok()?;
    let server = std::process::id();
    let shims: HashSet<u32> = running.iter().filter(|process| process.parent == server && process.name.eq_ignore_ascii_case("cmd.exe")).map(|process| process.pid).collect();
    let group = |process: &crate::process::Running| if shims.contains(&process.parent) { process.parent } else { process.pid };
    Some(running.iter().map(|process| (process.pid as i32, Process { parent: process.parent as i32, group: group(process) as i32 })).collect()).filter(|table: &HashMap<_, _>| !table.is_empty())
}

/// The thread each of the processes was started for, None for one of nobody's.
#[cfg(target_os = "macos")]
async fn threads_of(pids: &[i32]) -> Vec<(i32, Option<String>)> {
    let pids: Vec<String> = pids.iter().map(i32::to_string).collect();
    let text = output("ps", &["-E", "-ww", "-o", "pid=,command=", "-p", &pids.join(",")]).await.unwrap_or_default();
    text.lines().filter_map(|line| line.trim_start().split_once(' ')).filter_map(|(pid, command)| Some((pid.parse().ok()?, thread_of(command)))).collect()
}

#[cfg(not(target_os = "macos"))]
async fn threads_of(pids: &[i32]) -> Vec<(i32, Option<String>)> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let pids: Vec<Pid> = pids.iter().map(|pid| Pid::from_u32(*pid as u32)).collect();
    let read = move || {
        let Ok(mut system) = System::new() else { return Vec::new() };
        let what = ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always).with_environ(UpdateKind::Always);
        system.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), false, what);
        let known = |pid: &Pid| {
            let process = system.process(*pid)?;
            let command: Vec<_> = process.cmd().iter().chain(process.environ()).map(|word| word.to_string_lossy()).collect();
            Some((pid.as_u32() as i32, thread_of(&command.join(" "))))
        };
        pids.iter().filter_map(known).collect()
    };
    tokio::task::spawn_blocking(read).await.unwrap_or_default()
}

/// The thread in a process's environment, written after its arguments. A browser a tool
/// drives listens for its debugger only, which is no page to show.
fn thread_of(command: &str) -> Option<String> {
    if command.contains("--remote-debugging-port=") {
        return None;
    }
    let assignment = format!("{THREAD_ENV}=");
    command.split_whitespace().find_map(|word| word.strip_prefix(assignment.as_str())).filter(|id| !id.is_empty()).map(str::to_owned)
}

/// Whether the process is an agent itself, or runs in its group as its MCP servers do; agents
/// give each command they run a group of its own.
fn is_agent(table: &HashMap<i32, Process>, pid: i32, server: i32) -> bool {
    let Some(process) = table.get(&pid) else { return true };
    process.parent == server || table.get(&process.group).is_some_and(|leader| leader.parent == server)
}

/// The process group that stopping `pid` signals: the job. None when the group also holds this
/// server, a process it started itself (an agent, a terminal's shell) or one it runs under.
fn stoppable_group(table: &HashMap<i32, Process>, pid: i32, server: i32) -> Option<i32> {
    let group = table.get(&pid)?.group;
    let mut guarded = HashSet::from([server]);
    let mut parent = table.get(&server).map(|process| process.parent);
    while let Some(pid) = parent.filter(|pid| *pid > 1) {
        if !guarded.insert(pid) {
            break;
        }
        parent = table.get(&pid).map(|process| process.parent);
    }
    let shared = table.iter().any(|(pid, process)| process.group == group && (guarded.contains(pid) || process.parent == server));
    (group > 1 && !shared).then_some(group)
}

/// Whether the address answers with a web page, or sends the browser on to one.
async fn is_page(url: &Url) -> bool {
    let ask = async {
        let host = url.host_str()?;
        let port = url.port_or_known_default()?;
        let mut stream = tokio::net::TcpStream::connect((host.trim_matches(['[', ']']), port)).await.ok()?;
        let target = url.query().map_or(url.path().to_owned(), |query| format!("{}?{query}", url.path()));
        let request = format!("GET {target} HTTP/1.1\r\nHost: {host}:{port}\r\nAccept: text/html\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.ok()?;
        let mut head = Vec::new();
        let mut buffer = [0; 4096];
        while head.len() < 64 * 1024 && !head.windows(4).any(|end| end == b"\r\n\r\n") {
            match stream.read(&mut buffer).await.ok()? {
                0 => break,
                read => head.extend_from_slice(&buffer[..read]),
            }
        }
        Some(shows_page(&String::from_utf8_lossy(&head)))
    };
    // Plain HTTP only: a local HTTPS server's certificate is seldom one this server could check.
    url.scheme() == "http" && tokio::time::timeout(PAGE_TIMEOUT, ask).await.ok().flatten().unwrap_or(false)
}

fn shows_page(head: &str) -> bool {
    let head = head.split("\r\n\r\n").next().unwrap_or_default();
    let mut lines = head.lines();
    let status: u16 = lines.next().and_then(|line| line.split(' ').nth(1)).and_then(|code| code.parse().ok()).unwrap_or(0);
    let headers: Vec<(String, &str)> = lines.filter_map(|line| line.split_once(':')).map(|(name, value)| (name.to_ascii_lowercase(), value.trim())).collect();
    let header = |name: &str| headers.iter().find(|(key, _)| key == name).map(|(_, value)| *value).unwrap_or_default();
    match status {
        301 | 302 | 303 | 307 | 308 => !header("location").is_empty(),
        204 | 205 => false,
        200..=299 => matches!(header("content-type").split(';').next().unwrap_or_default().trim().to_ascii_lowercase().as_str(), "text/html" | "application/xhtml+xml"),
        _ => false,
    }
}

fn configured_urls(payload: &Value) -> Vec<Url> {
    let mut urls: Vec<Url> = Vec::new();
    for raw in payload["configuredUrls"].as_array().into_iter().flatten().take(MAX_CONFIGURED).filter_map(Value::as_str) {
        let Ok(mut url) = Url::parse(raw) else { continue };
        if !matches!(url.scheme(), "http" | "https") || !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]")) {
            continue;
        }
        if url.host_str() == Some("0.0.0.0") {
            let _ = url.set_host(Some("localhost"));
        }
        if !urls.contains(&url) {
            urls.push(url);
        }
    }
    urls
}

impl LocalServers {
    /// The listeners threads own. Nothing is run while no terminal or agent could have one.
    async fn owned(&self, state: &State, fresh: bool) -> Vec<Value> {
        let mut scan = self.scan.lock().await;
        if !fresh && scan.at.is_some_and(|at| at.elapsed() < FRESH) {
            return scan.servers.clone();
        }
        let shells = state.terminals.shells();
        let running = state.threads.running();
        // One scan follows the last agent's end; the first looks for servers of an earlier run.
        let agents = running || scan.agents || scan.at.is_none();
        scan.at = Some(Instant::now());
        scan.agents = running;
        if shells.is_empty() && !agents {
            scan.servers.clear();
            return Vec::new();
        }
        let (Some(listeners), Some(table)) = tokio::join!(listeners(), processes()) else { return scan.servers.clone() };
        let pids: HashSet<i32> = listeners.iter().map(|(_, pid, _)| *pid).collect();
        scan.threads.retain(|pid, _| pids.contains(pid));
        let unread: Vec<i32> = pids.iter().filter(|pid| !scan.threads.contains_key(pid)).copied().collect();
        if agents && !unread.is_empty() {
            scan.threads.extend(threads_of(&unread).await);
        }
        let server = std::process::id() as i32;
        let owner = |pid: i32| {
            let mut at = pid;
            while let Some(process) = table.get(&at) {
                if let Some((thread, terminal)) = shells.get(&(at as u32)) {
                    return Some(json!({ "terminal": { "threadId": thread, "terminalId": terminal }, "agent": null }));
                }
                if process.parent <= 1 || process.parent == at {
                    break;
                }
                at = process.parent;
            }
            let thread = scan.threads.get(&pid)?.as_ref()?;
            (!is_agent(&table, pid, server)).then(|| json!({ "terminal": null, "agent": { "threadId": thread } }))
        };
        // A port someone else listens on too may answer with their page, so it is not the thread's.
        let mut ports: std::collections::BTreeMap<u16, Option<Value>> = std::collections::BTreeMap::new();
        for (port, pid, name) in &listeners {
            let found = owner(*pid).map(|mut entry| {
                entry["host"] = json!("localhost");
                entry["port"] = json!(port);
                entry["url"] = json!(format!("http://localhost:{port}"));
                entry["processName"] = if name.is_empty() { Value::Null } else { json!(name) };
                entry["pid"] = json!(pid);
                entry
            });
            let entry = ports.entry(*port).or_insert_with(|| found.clone());
            if found.is_none() {
                *entry = None;
            }
        }
        let servers: Vec<Value> = ports.into_values().flatten().collect();
        scan.agents |= servers.iter().any(|server| !server["agent"].is_null());
        scan.servers = servers;
        scan.servers.clone()
    }

    async fn answers(&self, url: &Url) -> bool {
        let known = {
            let mut pages = self.pages.lock().unwrap_or_else(|p| p.into_inner());
            pages.retain(|_, (at, _)| at.elapsed() < PAGE_FRESH);
            pages.get(url.as_str()).map(|(_, page)| *page)
        };
        if let Some(page) = known {
            return page;
        }
        let page = is_page(url).await;
        self.pages.lock().unwrap_or_else(|p| p.into_inner()).insert(url.as_str().to_owned(), (Instant::now(), page));
        page
    }

    async fn list(&self, state: &State, configured: &[Url]) -> Vec<Value> {
        let mut servers = self.owned(state, false).await;
        for url in configured.iter().rev() {
            let port = url.port_or_known_default().unwrap_or(80);
            let answers = self.answers(url).await;
            match servers.iter_mut().find(|server| server["port"] == port) {
                Some(server) => server["url"] = json!(url.as_str()),
                None if answers => servers.push(json!({
                    "host": url.host_str(), "port": port, "url": url.as_str(), "processName": null, "pid": null, "terminal": null, "agent": null,
                })),
                None => {}
            }
        }
        servers.sort_by_key(|server| server["port"].as_u64());
        servers
    }

    /// `subscribeDiscoveredLocalServers`: the list now, then whenever it changes.
    pub async fn subscribe(&self, state: &State, payload: &Value, reply: &Reply) -> Exit {
        let configured = configured_urls(payload);
        let mut last = None;
        loop {
            let servers = self.list(state, &configured).await;
            if last.as_ref() != Some(&servers) {
                reply.chunk(vec![json!({ "servers": servers, "scannedAt": now(), "configuredUrlProbing": true })]).await;
                last = Some(servers);
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// `preview.stopLocalServer`: stops the job a listed server belongs to.
    pub async fn stop(&self, state: &State, payload: &Value) -> Exit {
        let fail = |reason: &str| Exit::fail(json!({ "_tag": "PreviewStopLocalServerError", "reason": reason }));
        let done = Exit::Success { value: Value::Null };
        // The process id comes from the page, so only what a scan now finds a thread owns is stopped.
        if !self.owned(state, true).await.iter().any(|server| server["pid"] == payload["pid"] && server["port"] == payload["port"]) {
            return fail("not-found");
        }
        let pid = payload["pid"].as_i64().unwrap_or(0) as i32;
        let Some(table) = processes().await else { return fail("signal-failed") };
        if !table.contains_key(&pid) {
            return done;
        }
        let Some(group) = stoppable_group(&table, pid, std::process::id() as i32) else { return fail("shared-group") };
        if let Err(error) = process::signal_group(group as u32, Signal::Terminate) {
            return if process::is_gone(&error) { done } else { fail("signal-failed") };
        }
        // SIGKILL goes only to a group that still has a member seen before, not to a reused id.
        let members: Vec<i32> = table.iter().filter(|(_, process)| process.group == group).map(|(pid, _)| *pid).collect();
        let deadline = Instant::now() + STOP_GRACE;
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let alive = processes().await.is_some_and(|table| members.iter().any(|pid| table.get(pid).is_some_and(|process| process.group == group)));
            if !alive {
                break;
            }
            if Instant::now() > deadline {
                let _ = process::signal_group(group as u32, Signal::Kill);
                break;
            }
        }
        self.owned(state, true).await;
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn listeners_on_this_computer_are_read() {
        let text = "p10\ncnode\nf20\nn127.0.0.1:5173\nn192.168.1.4:9000\np11\ncpython\nn*:8000\nn[::1]:8001\n";
        assert_eq!(parse_listeners(text), [(5173, 10, "node".to_owned()), (8000, 11, "python".to_owned()), (8001, 11, "python".to_owned())]);
    }

    #[test]
    fn an_agents_own_ports_are_not_its_servers() {
        // 100 is this server; 200 an agent it started, 201 its MCP server, 300 a command's group.
        let table = [(1, 0, 1), (50, 1, 50), (100, 50, 50), (200, 100, 200), (201, 200, 200), (300, 200, 300), (301, 300, 300)];
        let table: HashMap<i32, Process> = table.into_iter().map(|(pid, parent, group)| (pid, Process { parent, group })).collect();
        assert!(is_agent(&table, 200, 100) && is_agent(&table, 201, 100));
        assert!(!is_agent(&table, 301, 100));
        assert_eq!(stoppable_group(&table, 301, 100), Some(300));
        assert_eq!(stoppable_group(&table, 201, 100), None);
        assert_eq!(stoppable_group(&table, 50, 100), None);
        assert_eq!(thread_of("node server.js ZERUX_THREAD_ID=t1 HOME=/x").as_deref(), Some("t1"));
        assert_eq!(thread_of("chrome --remote-debugging-port=0 ZERUX_THREAD_ID=t1"), None);
    }

    #[test]
    fn only_pages_count_as_pages() {
        assert!(shows_page("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html>"));
        assert!(shows_page("HTTP/1.1 302 Found\r\nLocation: /login\r\n\r\n"));
        assert!(!shows_page("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{}"));
        assert!(!shows_page("SSH-2.0-OpenSSH_9.9\r\n"));
    }
}
