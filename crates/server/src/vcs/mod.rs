//! Version control for the UI. Status streams are
//! shared per folder: while a folder has viewers its status is read every few seconds and on
//! demand (after a checkout, pull or `vcs.refreshStatus`), and only changes are sent. Viewers
//! that want remote state also get a periodic `git fetch`, at the user's fetch interval.

pub mod actions;
pub mod changes;
pub mod checkpoints;
mod clone_url;
pub mod git;
pub mod host;
pub mod pulls;
pub mod refs;
pub mod repositories;
pub mod review;
pub mod status;
pub mod worktrees;
mod writer;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast, watch};
use zerux_protocol::Exit;

use crate::{State, task_folders};
use crate::background_settings::resolve;
use crate::rpc::Reply;
use status::Status;

/// How often a watched folder's status is read again.
const POLL: Duration = Duration::from_secs(3);
/// Longest wait after fetches keep failing (offline, no access).
const MAX_FETCH_BACKOFF: Duration = Duration::from_secs(15 * 60);
const FETCH_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a branch's pull request is shown before the site is asked again; longer when it
/// has none or the site did not answer.
const PULL_TTL: Duration = Duration::from_secs(60);
const NO_PULL_TTL: Duration = Duration::from_secs(5 * 60);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// One watched folder.
struct Hub {
    cwd: PathBuf,
    changes: broadcast::Sender<Value>,
    branch: watch::Sender<Option<(Option<String>, bool)>>,
    last: Mutex<Option<Status>>,
    viewers: AtomicUsize,
    remote_viewers: AtomicUsize,
    wake: Notify,
    pull: Mutex<BranchPull>,
}

/// The pull request of the checked-out branch, as last looked up.
#[derive(Default)]
struct BranchPull {
    branch: Option<String>,
    value: Value,
    /// Not asked again before this.
    next: Option<Instant>,
}

impl Hub {
    /// Looks the branch's pull request up when it is time to, in the background.
    fn look_up_pull(self: &Arc<Self>, state: &Arc<State>, status: &Status) {
        let hosted = matches!(status.local["sourceControlProvider"]["kind"].as_str(), Some("github" | "gitlab"));
        let branch = status.ref_name().filter(|_| hosted && status.remote["hasUpstream"] == true && status.local["isDefaultRef"] != true);
        let Some(branch) = branch else { return };
        {
            let mut pull = lock(&self.pull);
            if pull.branch.as_ref() != Some(&branch) {
                *pull = BranchPull { branch: Some(branch.clone()), ..BranchPull::default() };
            }
            if pull.next.is_some_and(|next| Instant::now() < next) {
                return;
            }
            pull.next = Some(Instant::now() + NO_PULL_TTL);
        }
        let (state, hub) = (Arc::clone(state), Arc::clone(self));
        tokio::spawn(async move {
            let Some(to) = actions::destination(&hub.cwd, &branch).await else { return };
            let Ok(site) = host::Host::of(&state, &hub.cwd, Some(&to.remote)).await else { return };
            let Ok(pulls) = site.pulls(&to.branch).await else { return };
            let found = pulls.iter().find(|p| p.state == "open").or(pulls.first());
            {
                let mut pull = lock(&hub.pull);
                if pull.branch.as_ref() != Some(&branch) {
                    return;
                }
                pull.value = found.map_or(Value::Null, host::Pull::status);
                pull.next = Some(Instant::now() + if found.is_some() { PULL_TTL } else { NO_PULL_TTL });
            }
            hub.refresh().await;
        });
    }

    /// Reads the status and sends what changed since the last read.
    async fn refresh(&self) -> Status {
        let mut next = status::read(&self.cwd).await;
        {
            let pull = lock(&self.pull);
            if pull.branch.is_some() && pull.branch == next.ref_name() && next.remote["hasUpstream"] == true {
                next.remote["pr"] = pull.value.clone();
            }
        }
        let previous = lock(&self.last).replace(next.clone());
        if let Some(previous) = previous {
            if previous.local != next.local {
                let _ = self.changes.send(json!({ "_tag": "localUpdated", "local": next.local }));
            }
            if previous.remote != next.remote {
                let _ = self.changes.send(json!({ "_tag": "remoteUpdated", "remote": next.remote }));
            }
        }
        self.branch.send_if_modified(|current| {
            let value = Some((next.ref_name(), next.is_repo()));
            let changed = *current != value;
            *current = value;
            changed
        });
        next
    }

    async fn current(&self) -> Status {
        let last = lock(&self.last).clone();
        match last {
            Some(status) => status,
            None => self.refresh().await,
        }
    }
}

/// Counts a viewer for as long as its stream runs.
struct Viewer {
    hub: Arc<Hub>,
    remote: bool,
}

impl Drop for Viewer {
    fn drop(&mut self) {
        self.hub.viewers.fetch_sub(1, Ordering::AcqRel);
        if self.remote {
            self.hub.remote_viewers.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

#[derive(Default)]
pub struct Vcs {
    hubs: Mutex<HashMap<PathBuf, Arc<Hub>>>,
}

fn key(cwd: &str) -> PathBuf {
    dunce::canonicalize(cwd).unwrap_or_else(|_| PathBuf::from(cwd))
}

/// The user's fetch interval; zero turns automatic fetching off.
fn fetch_interval(state: &State) -> Duration {
    Duration::from_millis(resolve(&state.settings.full()).git_fetch_ms())
}

/// `git fetch` for the current branch's remote.
async fn fetch(cwd: &Path) -> bool {
    git::run(cwd, &["fetch", "--quiet", "--prune"], Some(FETCH_TIMEOUT)).await.is_ok_and(|o| o.ok())
}

impl Vcs {
    /// A viewer of `cwd`'s hub, started when it has none: it polls until its last viewer leaves.
    /// The viewer is counted under the hubs lock, so a hub that is stopping is never joined.
    fn watch(&self, state: &Arc<State>, cwd: &str, remote: bool) -> Viewer {
        let mut hubs = lock(&self.hubs);
        let hub = self.hub(state, &mut hubs, cwd);
        hub.viewers.fetch_add(1, Ordering::AcqRel);
        if remote {
            hub.remote_viewers.fetch_add(1, Ordering::AcqRel);
        }
        Viewer { hub, remote }
    }

    fn hub(&self, state: &Arc<State>, hubs: &mut HashMap<PathBuf, Arc<Hub>>, cwd: &str) -> Arc<Hub> {
        let key = key(cwd);
        if let Some(hub) = hubs.get(&key) {
            return Arc::clone(hub);
        }
        let hub = Arc::new(Hub {
            cwd: key.clone(),
            changes: broadcast::channel(64).0,
            branch: watch::channel(None).0,
            last: Mutex::new(None),
            viewers: AtomicUsize::new(0),
            remote_viewers: AtomicUsize::new(0),
            wake: Notify::new(),
            pull: Mutex::new(BranchPull::default()),
        });
        hubs.insert(key.clone(), Arc::clone(&hub));
        let (state, polled) = (Arc::clone(state), Arc::clone(&hub));
        tokio::spawn(async move {
            let mut next_fetch = Instant::now();
            let mut backoff = Duration::ZERO;
            let mut first = true;
            loop {
                tokio::select! {
                    () = tokio::time::sleep(POLL) => {}
                    () = polled.wake.notified() => {}
                }
                {
                    let mut hubs = lock(&state.vcs.hubs);
                    if polled.viewers.load(Ordering::Acquire) == 0 {
                        hubs.remove(&polled.cwd);
                        return;
                    }
                }
                let interval = fetch_interval(&state);
                let due = polled.remote_viewers.load(Ordering::Acquire) > 0 && !interval.is_zero() && Instant::now() >= next_fetch;
                // The first fetch is what the viewer asked for; the later ones wait for a window in use.
                if due && (first || state.providers.activity.allows(&resolve(&state.settings.full())).await) {
                    first = false;
                    backoff = if fetch(&polled.cwd).await { Duration::ZERO } else { (backoff * 2).clamp(interval, MAX_FETCH_BACKOFF) };
                    next_fetch = Instant::now() + interval.max(backoff);
                }
                let status = polled.refresh().await;
                if polled.remote_viewers.load(Ordering::Acquire) > 0 {
                    polled.look_up_pull(&state, &status);
                }
            }
        });
        hub
    }

    /// Reads `cwd` again now, for every viewer (after a command changed the checkout).
    pub async fn changed(&self, cwd: &str) {
        let hub = lock(&self.hubs).get(&key(cwd)).cloned();
        if let Some(hub) = hub {
            hub.refresh().await;
        }
    }

    /// Reads `cwd` again after a commit, push or pull request, and asks for its pull request anew.
    pub async fn pull_changed(&self, cwd: &str) {
        let hub = lock(&self.hubs).get(&key(cwd)).cloned();
        if let Some(hub) = hub {
            lock(&hub.pull).next = None;
            hub.refresh().await;
            hub.wake.notify_one();
        }
    }

    /// `subscribeVcsStatus`.
    pub async fn subscribe_status(&self, state: &Arc<State>, payload: &Value, reply: &Reply) -> Exit {
        let Some(cwd) = payload["cwd"].as_str() else { return Exit::die("subscribeVcsStatus needs cwd") };
        let remote = payload["includeRemote"].as_bool() != Some(false);
        let omit_files = payload["omitWorkingTreeFiles"].as_bool() == Some(true);
        let viewer = self.watch(state, cwd, remote);
        let hub = &viewer.hub;
        let project = |local: &Value| if omit_files { status::without_files(local) } else { local.clone() };
        let mut changes = hub.changes.subscribe();
        let first = hub.current().await;
        reply.chunk(vec![json!({ "_tag": "snapshot", "local": project(&first.local), "remote": first.remote })]).await;
        loop {
            match changes.recv().await {
                Ok(mut change) => {
                    if change["_tag"] == "localUpdated" {
                        change["local"] = project(&change["local"]);
                    }
                    reply.chunk(vec![change]).await;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let now = hub.current().await;
                    reply.chunk(vec![json!({ "_tag": "localUpdated", "local": project(&now.local) }), json!({ "_tag": "remoteUpdated", "remote": now.remote })]).await;
                }
                Err(broadcast::error::RecvError::Closed) => return Exit::Success { value: Value::Null },
            }
        }
    }

    /// `subscribeVcsBranch`: the checked-out branch, then each change of it.
    pub async fn subscribe_branch(&self, state: &Arc<State>, payload: &Value, reply: &Reply) -> Exit {
        let Some(cwd) = payload["cwd"].as_str() else { return Exit::die("subscribeVcsBranch needs cwd") };
        let viewer = self.watch(state, cwd, false);
        let hub = &viewer.hub;
        let mut branch = hub.branch.subscribe();
        hub.current().await;
        loop {
            let value = branch.borrow_and_update().clone();
            if let Some((ref_name, is_repo)) = value {
                reply.chunk(vec![json!({ "refName": ref_name, "isRepo": is_repo })]).await;
            }
            if branch.changed().await.is_err() {
                return Exit::Success { value: Value::Null };
            }
        }
    }

    /// `vcs.refreshStatus`: reads now (fetching first unless `localOnly`).
    pub async fn refresh_status(&self, state: &Arc<State>, payload: &Value) -> Exit {
        let Some(cwd) = payload["cwd"].as_str() else { return Exit::die("vcs.refreshStatus needs cwd") };
        if payload["localOnly"].as_bool() != Some(true) && !fetch_interval(state).is_zero() {
            fetch(&key(cwd)).await;
        }
        let hub = lock(&self.hubs).get(&key(cwd)).cloned();
        let now = match hub {
            Some(hub) => hub.refresh().await,
            None => status::read(&key(cwd)).await,
        };
        if payload["omitResult"].as_bool() == Some(true) {
            let refs = git::read(&key(cwd), &["for-each-ref", "--format=%(refname) %(objectname)", "refs/heads", "refs/remotes"]).await;
            let mut value = json!({ "omitted": true });
            if let Some(refs) = refs {
                value["refsDigest"] = json!(git::digest(&refs));
            }
            return Exit::Success { value };
        }
        Exit::Success { value: now.merged() }
    }

    /// The other `vcs.*` commands. Those that change the checkout refresh its viewers.
    pub async fn command(&self, state: &Arc<State>, tag: &str, payload: &Value) -> Exit {
        let Some(cwd_text) = payload["cwd"].as_str() else { return Exit::die(format!("{tag} needs cwd")) };
        let cwd = PathBuf::from(cwd_text);
        let text = |key: &str| payload[key].as_str().unwrap_or_default();
        let exit = match tag {
            "vcs.refreshBranch" => {
                self.changed(cwd_text).await;
                return Exit::Success { value: Value::Null };
            }
            "vcs.listRefs" => return refs::list(&cwd, payload).await,
            "vcs.switchRef" => refs::switch(&cwd, cwd_text, text("refName")).await,
            "vcs.createRef" => refs::create(&cwd, cwd_text, text("refName"), payload["switchRef"].as_bool() == Some(true)).await,
            "vcs.pull" => refs::pull(&cwd, cwd_text).await,
            "vcs.init" => refs::init(&cwd, cwd_text).await,
            "vcs.createWorktree" => match task_folders::create_for(state, &cwd, payload).await {
                Some(exit) => exit,
                None => refs::create_worktree(state, &cwd, payload).await,
            },
            "vcs.removeWorktree" => {
                let (path, force) = (cwd.join(text("path")), payload["force"].as_bool() == Some(true));
                state.claude.leave(&path).await;
                match task_folders::find(state, &path).ok().flatten().filter(|folder| path == folder.root || path == folder.project_path) {
                    Some(folder) => task_folders::remove(state, folder, force).await,
                    None => refs::remove_worktree(&cwd, cwd_text, text("path"), force).await,
                }
            }
            _ => return Exit::die(format!("Unknown request tag: {tag}")),
        };
        self.changed(cwd_text).await;
        exit
    }
}

/// Where new worktrees go: the user's folder (`worktreesDirectory`), else `<data>/worktrees`.
pub fn worktrees_dir(state: &State) -> PathBuf {
    match state.settings.full().get("worktreesDirectory").and_then(Value::as_str).map(str::trim).filter(|d| !d.is_empty()) {
        Some(dir) => crate::agent::expand_home(dir),
        None => state.options.data_dir.join("worktrees"),
    }
}
