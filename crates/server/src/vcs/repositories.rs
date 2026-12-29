//! Repositories on GitHub and GitLab: looking one up, cloning it, and publishing a checkout as a
//! new one. The sites are asked through the user's `gh` and `glab`; there is no sign-in app, so its
//! methods say so.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;
use tokio::time::Instant;
use zerux_protocol::Exit;

use super::clone_url::{self, CloneUrl, Protocol};
use super::host::{Host, Kind};
use super::status::Remotes;
use super::{git, status};
use crate::State;
use crate::paths::{self, expand_home, resolve};

/// A clone the caller waits for ends here; a tracked one has progress and Cancel instead.
const CLONE_TIMEOUT: Duration = Duration::from_secs(120);
/// git says nothing while a transfer waits on the network. After this long the clone is shown as
/// stalled, so its last speed does not look current.
const STALL_AFTER: Duration = Duration::from_secs(20);
/// git-lfs says nothing while one object downloads; its partial files are looked at this often.
const LFS_POLL: Duration = Duration::from_secs(2);
/// Lines of git's own words kept for the error.
const TAIL_LINES: usize = 4;

/// A `SourceControlRepositoryError`, with why git was refused when it says.
#[derive(Debug)]
pub struct Failure {
    operation: &'static str,
    provider: String,
    pub detail: String,
    reason: Option<&'static str>,
}

impl Failure {
    pub fn new(operation: &'static str, provider: &str, detail: impl Into<String>) -> Failure {
        Failure { operation, provider: provider.to_owned(), detail: detail.into(), reason: None }
    }

    pub fn wire(&self) -> Value {
        json!({ "_tag": "SourceControlRepositoryError", "provider": self.provider, "operation": self.operation, "detail": self.detail })
    }

    fn ssh_refused(&self) -> bool {
        matches!(self.reason, Some("authentication_failed" | "host_key_unverified"))
    }
}

/// The addresses of a repository on its site.
#[derive(Clone, Debug)]
pub struct Repository {
    provider: Kind,
    name: String,
    url: String,
    ssh_url: String,
}

impl Repository {
    fn read(provider: Kind, value: &Value) -> Option<Repository> {
        let (name, url, ssh_url) = match provider {
            Kind::GitHub => ("full_name", "html_url", "ssh_url"),
            Kind::GitLab => ("path_with_namespace", "web_url", "ssh_url_to_repo"),
        };
        let text = |key: &str| value[key].as_str().filter(|text| !text.is_empty()).map(str::to_owned);
        Some(Repository { provider, name: text(name)?, url: text(url)?, ssh_url: text(ssh_url)? })
    }

    pub fn wire(&self) -> Value {
        json!({ "provider": self.provider.id(), "nameWithOwner": self.name, "url": self.url, "sshUrl": self.ssh_url })
    }

    fn address(&self, protocol: Option<&str>) -> &str {
        if protocol == Some("https") { &self.url } else { &self.ssh_url }
    }
}

/// The host and `owner/name` a repository was named by: a page or clone URL, `host/owner/name`,
/// or just `owner/name`.
fn locate(kind: Kind, repository: &str) -> (Option<String>, String) {
    let text = repository.trim();
    if text.contains("://") || text.contains('@') {
        if let Some(url) = CloneUrl::parse(text) {
            let path = url.repository();
            // The page of something inside the repository names the repository too.
            let path = match kind {
                Kind::GitHub => path.splitn(3, '/').take(2).collect::<Vec<_>>().join("/"),
                Kind::GitLab => path.split("/-").next().unwrap_or(path).to_owned(),
            };
            return (Some(url.host.to_ascii_lowercase()), path.strip_suffix(".git").unwrap_or(&path).to_owned());
        }
    }
    let path = text.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    match path.split_once('/') {
        Some((host, rest)) if kind == Kind::GitHub && rest.contains('/') && host.contains('.') => (Some(host.to_ascii_lowercase()), rest.to_owned()),
        _ => (None, path.to_owned()),
    }
}

/// A path as one segment of an API address.
fn segment(text: &str) -> String {
    text.bytes().fold(String::new(), |mut out, byte| {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(char::from(byte)),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
        out
    })
}

fn is_missing(error: &str) -> bool {
    error.contains("HTTP 404") || error.contains("404 Not Found")
}

/// One call to the site's API.
async fn api(host: &Host, site: Option<&str>, method: &str, path: &str, fields: &[(&str, String)]) -> Result<Value, String> {
    let mut args = vec!["api"];
    if let Some(site) = site {
        args.extend(["--hostname", site]);
    }
    args.extend(["--method", method, path]);
    let fields: Vec<String> = fields.iter().map(|(key, value)| format!("{key}={value}")).collect();
    for field in &fields {
        // `--field` reads `true` and `false` as such; names go as they are written.
        args.extend([if field.starts_with("private=") { "--field" } else { "--raw-field" }, field]);
    }
    host.decode(&host.run(&args, None).await?)
}

async fn login(host: &Host, site: Option<&str>) -> Result<String, String> {
    let user = api(host, site, "GET", "user", &[]).await?;
    user["login"].as_str().map(str::to_owned).ok_or_else(|| "GitHub did not say who is signed in.".to_owned())
}

/// The site a request names, by its tool.
async fn site(state: &State, operation: &'static str, provider: &str, cwd: &Path) -> Result<Host, Failure> {
    let refuse = |detail: String| Failure::new(operation, provider, detail);
    let kind = match provider {
        "github" => Kind::GitHub,
        "gitlab" => Kind::GitLab,
        "unknown" | "" => return Err(refuse("Choose a source control provider before continuing.".to_owned())),
        other => return Err(refuse(format!("Zerux works with GitHub and GitLab; '{other}' is not one of them."))),
    };
    Host::tool(state, kind, cwd).await.map_err(refuse)
}

async fn look_up(state: &State, provider: &str, repository: &str, cwd: &Path) -> Result<Repository, Failure> {
    let refuse = |detail: String| Failure::new("lookupRepository", provider, detail);
    let host = site(state, "lookupRepository", provider, cwd).await?;
    let (site, mut path) = locate(host.kind, repository);
    if host.kind == Kind::GitHub && !path.contains('/') && !path.is_empty() {
        path = format!("{}/{path}", login(&host, site.as_deref()).await.map_err(refuse)?);
    }
    if !path.contains('/') || path.contains(char::is_whitespace) {
        return Err(refuse("Repositories are named owner/name.".to_owned()));
    }
    let address = match host.kind {
        Kind::GitHub => format!("repos/{path}"),
        Kind::GitLab => format!("projects/{}", segment(&path)),
    };
    let found = api(&host, site.as_deref(), "GET", &address, &[]).await.map_err(|error| {
        refuse(if is_missing(&error) { format!("Repository {path} was not found. Check the owner and name and try again.") } else { error })
    })?;
    Repository::read(host.kind, &found).ok_or_else(|| refuse(format!("{} gave an answer Zerux could not read.", host.kind.label())))
}

/// A clone about to start: its folder, which is empty or missing, and where it comes from.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub destination: PathBuf,
    /// What git is given; it may carry a login and never leaves the server.
    url: String,
    pub repository: Option<Repository>,
    provider: String,
    protocol: Option<String>,
}

impl Prepared {
    pub fn remote_url(&self) -> String {
        clone_url::without_login(&self.url)
    }

    pub fn failure(&self, detail: &str) -> Failure {
        Failure::new("cloneRepository", &self.provider, detail)
    }

    /// Where to try next when the host refuses: HTTPS after SSH, and SSH after GitHub's HTTPS.
    /// A protocol the user chose, or a URL with a login in it, is kept to.
    fn fallback(&self) -> Option<(Protocol, String)> {
        let from = CloneUrl::parse(&self.url)?.protocol;
        let chosen = self.protocol.as_deref();
        let url = match from {
            Protocol::Ssh if chosen != Some("ssh") => match &self.repository {
                Some(repository) if repository.ssh_url == self.url => Some(repository.url.clone()),
                _ => clone_url::over(&self.url, Protocol::Https),
            },
            Protocol::Https if chosen != Some("https") && self.url.starts_with("https://") && self.remote_url() == self.url => {
                let github = status::host_of(&self.url).is_some_and(|host| host.split('.').any(|label| label == "github"));
                github.then(|| clone_url::over(&self.url, Protocol::Ssh)).flatten()
            }
            _ => None,
        }?;
        let to = if from == Protocol::Ssh { Protocol::Https } else { Protocol::Ssh };
        (url != self.url).then_some((to, url))
    }
}

/// Checks what a clone needs before anything is written.
pub async fn prepare_clone(state: &State, input: &Value) -> Result<Prepared, Failure> {
    let text = |key: &str| input[key].as_str().map(str::trim).filter(|text| !text.is_empty());
    let provider = text("provider").unwrap_or("unknown");
    let refuse = |detail: &str| Failure::new("cloneRepository", provider, detail);
    let destination = text("destinationPath").ok_or_else(|| refuse("Choose a destination path before cloning."))?;
    let destination = resolve(&state.options.cwd, &expand_home(destination));
    match std::fs::read_dir(&destination) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(refuse("Destination path already exists and is not empty."));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(refuse("Destination path already exists and is not a directory.")),
    }
    let parent = destination.parent().unwrap_or(Path::new("/"));
    std::fs::create_dir_all(parent).map_err(|error| refuse(&format!("Could not create {}: {error}", paths::text(parent))))?;
    let protocol = text("protocol").map(str::to_owned);
    let repository = match text("repository").filter(|_| provider != "unknown") {
        Some(name) => Some(look_up(state, provider, name, parent).await?),
        None => None,
    };
    let url = match &repository {
        Some(repository) => repository.address(protocol.as_deref()).to_owned(),
        None => text("remoteUrl").ok_or_else(|| refuse("Enter a repository path or clone URL before cloning."))?.to_owned(),
    };
    Ok(Prepared { destination, url, repository, provider: provider.to_owned(), protocol })
}

/// How far a clone is.
#[derive(Debug, PartialEq)]
pub enum Progress {
    At { stage: &'static str, percent: Option<u8>, detail: Option<String> },
    Stalled,
}

/// Reads one redraw of git's progress; None for anything else it prints.
fn progress(line: &str) -> Option<Progress> {
    const STAGES: [(&str, &str); 8] = [
        ("remote: Enumerating objects", "counting"),
        ("remote: Counting objects", "counting"),
        ("remote: Compressing objects", "counting"),
        ("Receiving objects", "receiving"),
        ("Resolving deltas", "resolving"),
        ("Updating files", "checkout"),
        ("Checking out files", "checkout"),
        ("Filtering content", "checkout"),
    ];
    let line = line.trim();
    let (prefix, stage) = STAGES.iter().find(|(prefix, _)| line.starts_with(prefix))?;
    let bare = Progress::At { stage, percent: None, detail: None };
    // `: 45% (45/100), 1.20 MiB | 1.00 MiB/s, done.`
    let Some((percent, rest)) = line[prefix.len()..].trim_start_matches(':').trim_start().split_once('%') else { return Some(bare) };
    let (Ok(percent), Some((_, tail))) = (percent.parse::<u32>(), rest.split_once(')')) else { return Some(bare) };
    let tail = tail.trim_end();
    let tail = tail.strip_suffix(", done.").unwrap_or(tail);
    let detail = tail.trim_start_matches(',').trim();
    Some(Progress::At { stage, percent: Some(percent.min(100) as u8), detail: (!detail.is_empty() && detail != "done.").then(|| detail.to_owned()) })
}

/// The bytes git-lfs has of objects it is still downloading.
fn lfs_partial(destination: &Path) -> u64 {
    let entries = std::fs::read_dir(destination.join(".git/lfs/incomplete")).into_iter().flatten().flatten();
    entries.filter_map(|entry| entry.metadata().ok()).map(|meta| meta.len()).sum()
}

fn lfs_line(bytes: u64, percent: Option<u8>) -> Progress {
    let mib = bytes as f64 / 1024.0 / 1024.0;
    let size = if mib >= 1024.0 { format!("{:.2} GiB", mib / 1024.0) } else { format!("{mib:.1} MiB") };
    Progress::At { stage: "checkout", percent, detail: Some(format!("Downloading Git LFS objects: {size} in progress")) }
}

/// Runs one `git clone`, telling `report` how it goes. Dropping the future kills git.
async fn run_clone(prepared: &Prepared, url: &str, quiet_ssh: bool, report: &(dyn Fn(Progress) + Send + Sync)) -> Result<(), Failure> {
    let failed = |detail: String| prepared.failure(&detail);
    let name = prepared.destination.file_name().unwrap_or_default();
    let mut command = crate::process::background("git");
    command
        .args(["clone", "--progress", "--", url])
        .arg(name)
        .current_dir(prepared.destination.parent().unwrap_or(Path::new("/")))
        // Progress at once and in English; a prompt nobody sees would wait for ever.
        .env("GIT_PROGRESS_DELAY", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LANGUAGE", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if quiet_ssh {
        command.env("SSH_ASKPASS", "").env("SSH_ASKPASS_REQUIRE", "never");
    }
    if let Some(path) = crate::agent::login_path().await {
        command.env("PATH", path);
    }
    let mut child = command.spawn().map_err(|error| failed(format!("Could not run git: {error}")))?;
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let (mut buffer, mut line) = ([0u8; 4096], Vec::new());
    let mut tail: Vec<String> = Vec::new();
    let mut poll = tokio::time::interval(LFS_POLL);
    let (mut heard, mut stalled, mut partial, mut filtered) = (Instant::now(), false, 0, None);
    loop {
        let count = tokio::select! {
            count = stderr.read(&mut buffer) => count.unwrap_or(0),
            _ = poll.tick() => {
                let bytes = lfs_partial(&prepared.destination);
                if bytes > 0 && bytes != partial {
                    (heard, stalled) = (Instant::now(), false);
                    report(lfs_line(bytes, filtered));
                } else if !stalled && heard.elapsed() >= STALL_AFTER {
                    stalled = true;
                    report(Progress::Stalled);
                }
                partial = bytes;
                continue;
            }
        };
        for byte in buffer[..count].iter().copied().chain((count == 0).then_some(b'\n')) {
            // Each redraw of a progress line ends in a bare CR.
            if byte != b'\r' && byte != b'\n' {
                line.push(byte);
                continue;
            }
            let text = String::from_utf8_lossy(&line).trim().to_owned();
            line.clear();
            if let Some(progress) = progress(&text) {
                if let (true, Progress::At { percent, .. }) = (text.starts_with("Filtering content"), &progress) {
                    filtered = *percent;
                }
                (heard, stalled) = (Instant::now(), false);
                report(progress);
            } else if !text.is_empty() && !text.starts_with("Cloning into") {
                tail.push(text);
                if tail.len() > TAIL_LINES {
                    tail.remove(0);
                }
            }
        }
        if count == 0 {
            break;
        }
    }
    let status = child.wait().await.map_err(|error| failed(format!("Could not run git: {error}")))?;
    if status.success() {
        return Ok(());
    }
    let said = tail.join(" ");
    let mut failure = failed(if said.is_empty() { "The repository could not be cloned.".to_owned() } else { clone_url::redact(&said) });
    failure.reason = git::reason(&said);
    Err(failure)
}

/// Clones, trying the other protocol when the host refuses the first. Returns the URL that
/// worked, as clients may see it.
pub async fn clone(prepared: &Prepared, report: &(dyn Fn(Progress) + Send + Sync)) -> Result<String, Failure> {
    let first = match run_clone(prepared, &prepared.url, false, report).await {
        Ok(()) => return Ok(prepared.remote_url()),
        Err(failure) => failure,
    };
    let Some((protocol, url)) = prepared.fallback() else { return Err(first) };
    if !(if protocol == Protocol::Https { first.ssh_refused() } else { first.reason == Some("authentication_failed") }) {
        return Err(first);
    }
    match run_clone(prepared, &url, protocol == Protocol::Ssh, report).await {
        Ok(()) => Ok(clone_url::without_login(&url)),
        Err(second) => {
            let sentence = |text: &str| if text.ends_with(['.', '!', '?']) { text.to_owned() } else { format!("{text}.") };
            let detail = match protocol {
                Protocol::Https => format!("{} Cloning over HTTPS instead also failed: {}", sentence(&first.detail), second.detail),
                Protocol::Ssh => format!(
                    "{} Cloning over SSH instead also failed: {} Run `gh auth setup-git` on this machine or add an SSH key to your GitHub account, then retry.",
                    sentence(&first.detail),
                    sentence(&second.detail)
                ),
            };
            Err(prepared.failure(&detail))
        }
    }
}

/// Clones for a caller that waits, at most `limit`. Dropping the future stops git.
pub async fn clone_repository(state: &State, input: &Value, limit: Option<Duration>) -> Result<Value, Failure> {
    let prepared = prepare_clone(state, input).await?;
    let cloning = clone(&prepared, &|_| {});
    let url = match limit {
        Some(limit) => tokio::time::timeout(limit, cloning).await.map_err(|_| prepared.failure(&format!("The clone timed out after {}m.", limit.as_secs() / 60)))??,
        None => cloning.await?,
    };
    Ok(json!({ "cwd": paths::text(&prepared.destination), "remoteUrl": url, "repository": prepared.repository.as_ref().map(Repository::wire) }))
}

/// Removes what an unfinished clone left, keeping its folder. Refuses a folder with files that
/// did not come from the clone.
pub async fn discard_clone(destination: &Path) -> Result<(), Failure> {
    let refuse = |detail: &str| Failure::new("discardClone", "unknown", detail);
    for attempt in 0.. {
        let names: Vec<_> = match std::fs::read_dir(destination) {
            Ok(entries) => entries.flatten().map(|entry| entry.file_name()).collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(_) => return Err(refuse("The clone destination could not be inspected.")),
        };
        // A removal that failed half way may have taken `.git` first.
        if attempt == 0 && !names.is_empty() && !names.iter().any(|name| name == ".git") {
            return Err(refuse("Destination path contains files that are not from the clone."));
        }
        let folder = destination.to_owned();
        let removed = tokio::task::spawn_blocking(move || {
            if folder.exists() {
                std::fs::remove_dir_all(&folder)?;
            }
            std::fs::create_dir_all(&folder)
        });
        match removed.await {
            Ok(Ok(())) => return Ok(()),
            // git's helpers may still be closing their files.
            _ if attempt < 5 => tokio::time::sleep(Duration::from_millis(200)).await,
            _ => return Err(refuse("The partial clone could not be removed.")),
        }
    }
    Ok(())
}

async fn create(host: &Host, input: &Value) -> Result<Repository, String> {
    let given = input["repository"].as_str().unwrap_or_default();
    let private = input["visibility"] != "public";
    let (site, path) = locate(host.kind, given);
    let site = input["expectedHost"].as_str().map(str::to_owned).or(site);
    let site = site.as_deref();
    let created = match host.kind {
        Kind::GitHub => {
            let (owner, name) = path.split_once('/').map_or((None, path.as_str()), |(owner, name)| (Some(owner), name));
            let own = match owner {
                Some(owner) => login(host, site).await?.eq_ignore_ascii_case(owner),
                None => true,
            };
            let address = if own { "user/repos".to_owned() } else { format!("orgs/{}/repos", segment(owner.unwrap_or_default())) };
            let fields = [("name", name.to_owned()), ("private", private.to_string())];
            api(host, site, "POST", &address, &fields).await.map_err(|error| {
                if is_missing(&error) { format!("No organization named {} that this account can create repositories in.", owner.unwrap_or("that")) } else { error }
            })?
        }
        Kind::GitLab => {
            let (group, name) = path.rsplit_once('/').map_or((None, path.as_str()), |(group, name)| (Some(group), name));
            let visibility = if private { "private" } else { "public" };
            let mut fields = vec![("path", name.to_owned()), ("name", name.to_owned()), ("visibility", visibility.to_owned())];
            if let Some(group) = group {
                let found = api(host, site, "GET", &format!("namespaces/{}", segment(group)), &[]).await?;
                let id = found["id"].as_u64().ok_or_else(|| format!("GitLab has no group named {group}."))?;
                fields.push(("namespace_id", id.to_string()));
            }
            api(host, site, "POST", "projects", &fields).await?
        }
    };
    Repository::read(host.kind, &created).ok_or_else(|| format!("{} gave an answer Zerux could not read.", host.kind.label()))
}

/// The remote that already points at the repository, else a new one under a free name.
async fn ensure_remote(cwd: &Path, preferred: &str, url: &str) -> Result<String, String> {
    let key = |url: &str| CloneUrl::parse(url).map(|parsed| format!("{}/{}", parsed.host, parsed.repository()).to_lowercase());
    let wanted = key(url);
    let remotes = Remotes::read(cwd).await;
    if let Some((name, _)) = remotes.names.iter().find(|(_, other)| other == url || (wanted.is_some() && key(other) == wanted)) {
        return Ok(name.clone());
    }
    let taken = |name: &str| remotes.names.iter().any(|(other, _)| other == name);
    let free = |n: usize| if n == 0 { preferred.to_owned() } else { format!("{preferred}-{n}") };
    let name = (0..).map(free).find(|name| !taken(name)).unwrap_or_default();
    match git::run(cwd, &["remote", "add", "--", &name, url], git::READ).await {
        Ok(output) if output.ok() => Ok(name),
        Ok(output) => Err(git::detail(&output, "The remote could not be added.")),
        Err(error) => Err(error),
    }
}

async fn publish(state: &State, input: &Value) -> Result<Value, Failure> {
    let provider = input["provider"].as_str().unwrap_or("unknown");
    let cwd = expand_home(input["cwd"].as_str().unwrap_or_default());
    let refuse = |detail: String| Failure::new("publishRepository", provider, detail);
    let host = site(state, "publishRepository", provider, &cwd).await?;
    let repository = create(&host, input).await.map_err(refuse)?;
    let protocol = input["protocol"].as_str();
    let mut url = repository.address(protocol).to_owned();
    let preferred = input["remoteName"].as_str().map(str::trim).filter(|name| !name.is_empty()).unwrap_or("origin");
    let remote = ensure_remote(&cwd, preferred, &url).await.map_err(refuse)?;
    let branch = git::read(&cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await.map(|text| text.trim().to_owned());
    let answer = |url: &str, branch: &str, status: &str| json!({ "repository": repository.wire(), "remoteName": remote, "remoteUrl": url, "branch": branch, "status": status });
    if git::read(&cwd, &["rev-parse", "--verify", "--quiet", "HEAD"]).await.is_none() {
        return Ok(answer(&url, branch.as_deref().unwrap_or("main"), "remote_added"));
    }
    let Some(branch) = branch else { return Err(refuse("Cannot push from detached HEAD.".to_owned())) };
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    loop {
        // Nobody follows the push line by line.
        let (lines, _) = mpsc::unbounded_channel();
        let pushed = git::run_live(&cwd, &["push", "--set-upstream", "--", &remote, &refspec], None, &lines).await;
        let reason = match &pushed {
            Ok(output) if output.ok() => return Ok(answer(&url, &branch, "pushed")),
            Ok(output) => git::reason(&output.stderr),
            Err(_) => None,
        };
        let refused = matches!(reason, Some("authentication_failed" | "host_key_unverified"));
        // An SSH address nobody asked for gives way to HTTPS, or every later push fails too.
        if refused && protocol != Some("ssh") && url == repository.ssh_url {
            let switched = git::run(&cwd, &["remote", "set-url", &remote, &repository.url], git::READ).await;
            if switched.is_ok_and(|output| output.ok()) {
                url = repository.url.clone();
                continue;
            }
        }
        return Err(refuse(push_failure(&repository, &remote, &url, reason)));
    }
}

/// The repository exists by now, so the advice is to fix the access and push. git's own words
/// could hold a login and are left out.
fn push_failure(repository: &Repository, remote: &str, url: &str, reason: Option<&str>) -> String {
    let created = format!("Created {} and added it as remote \"{remote}\", but the push failed", repository.name);
    let switch = format!("switch the remote to HTTPS with \"git remote set-url {remote} {}\"", repository.url);
    match reason {
        Some("authentication_failed") if url == repository.ssh_url => {
            format!("{created} because SSH authentication was rejected. Add an SSH key to your account, or {switch}, then push again.")
        }
        Some("authentication_failed") => format!("{created} because Git could not authenticate. Check your Git credentials, then push again."),
        Some("host_key_unverified") => {
            format!("{created} because the host's SSH key is not trusted yet. Verify it by connecting once with ssh, or {switch}, then push again.")
        }
        _ => format!("{created}. Fix the problem, then push again."),
    }
}

/// The GitLab host a checkout would be published to, when it is certain; GitHub names none.
async fn publish_host(state: &State, input: &Value) -> Option<String> {
    let cwd = expand_home(input["cwd"].as_str()?);
    if input["provider"] != "gitlab" {
        return None;
    }
    let host = Host::tool(state, Kind::GitLab, &cwd).await.ok()?;
    let remotes = Remotes::read(&cwd).await;
    if let Some((_, url)) = remotes.names.first() {
        let first = status::host_of(url)?;
        let alone = remotes.names.iter().all(|(_, url)| status::host_of(url).as_ref() == Some(&first));
        let signed_in = host.gitlab_accounts().await;
        return (alone && signed_in.len() == 1 && signed_in[0] == first).then_some(first);
    }
    let named = host.run(&["config", "get", "host"], None).await.ok()?;
    let named = named.trim();
    Some(if named.is_empty() { "gitlab.com".to_owned() } else { named.to_owned() }).filter(|host| !host.contains(char::is_whitespace))
}

pub async fn command(state: &Arc<State>, tag: &str, payload: &Value) -> Exit {
    let provider = payload["provider"].as_str().unwrap_or("unknown");
    let answer = |result: Result<Value, Failure>| match result {
        Ok(value) => Exit::Success { value },
        Err(failure) => Exit::fail(failure.wire()),
    };
    match tag {
        "sourceControl.lookupRepository" => {
            let cwd = payload["cwd"].as_str().map_or_else(|| state.options.cwd.clone(), expand_home);
            answer(look_up(state, provider, payload["repository"].as_str().unwrap_or_default(), &cwd).await.map(|found| found.wire()))
        }
        "sourceControl.cloneRepository" => answer(clone_repository(state, payload, Some(CLONE_TIMEOUT)).await),
        "sourceControl.publishRepository" => {
            let published = publish(state, payload).await;
            // A failed push still leaves the new remote.
            state.vcs.changed(payload["cwd"].as_str().unwrap_or_default()).await;
            answer(published)
        }
        "sourceControl.publishHost" => Exit::Success { value: json!({ "host": publish_host(state, payload).await }) },
        "sourceControl.appAccess" => Exit::Success { value: json!({ "status": "signed-out" }) },
        // Only a sign-in app could say; the prompt to star is not shown again either way.
        "sourceControl.starred" | "sourceControl.star" => Exit::Success { value: json!(false) },
        // `signInStart`, `signInWait`, `signInCancel`: there is no such app.
        _ => Exit::fail(json!({
            "_tag": "SourceControlSignInError",
            "provider": provider,
            "host": payload["host"].as_str().unwrap_or_default(),
            "reason": "unsupported",
            "detail": format!("Zerux uses the sign-in of the command-line tool. Run `{} auth login` in a terminal.", if provider == "gitlab" { "glab" } else { "gh" }),
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_gits_progress() {
        let at = |stage, percent, detail: Option<&str>| Some(Progress::At { stage, percent, detail: detail.map(str::to_owned) });
        assert_eq!(progress("Receiving objects:  45% (45/100), 1.20 MiB | 1.00 MiB/s"), at("receiving", Some(45), Some("1.20 MiB | 1.00 MiB/s")));
        assert_eq!(progress("Resolving deltas: 100% (7/7), done."), at("resolving", Some(100), None));
        assert_eq!(progress("remote: Enumerating objects: 9, done."), at("counting", None, None));
        assert_eq!(progress("fatal: repository not found"), None);
    }

    #[test]
    fn a_repository_is_named_in_many_ways() {
        let named = |kind, text: &str| locate(kind, text);
        let on = |host: &str, path: &str| (Some(host.to_owned()), path.to_owned());
        assert_eq!(named(Kind::GitHub, "https://github.com/acme/web/pull/3"), on("github.com", "acme/web"));
        assert_eq!(named(Kind::GitHub, "git@GitHub.com:acme/web.git"), on("github.com", "acme/web"));
        assert_eq!(named(Kind::GitHub, "ghe.corp.dev/acme/web"), on("ghe.corp.dev", "acme/web"));
        assert_eq!(named(Kind::GitHub, " acme/web "), (None, "acme/web".to_owned()));
        assert_eq!(named(Kind::GitLab, "https://gitlab.com/a/b/web/-/merge_requests/4"), on("gitlab.com", "a/b/web"));
        assert_eq!(named(Kind::GitLab, "a/b/web"), (None, "a/b/web".to_owned()));
        assert_eq!(segment("a/b c"), "a%2Fb%20c");
    }
}
