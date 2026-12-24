//! GitHub and GitLab through their command-line tools (`gh`, `glab`), with the sign-in the user
//! already has there: pull requests of a branch, opening one, and `server.discoverSourceControl`.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::OnceCell;

use super::git;
use super::status::{Remotes, hosting};
use crate::State;
use crate::agent;
use crate::instances::Program;

const TIMEOUT: Duration = Duration::from_secs(60);
const PR_FIELDS: &str = "number,title,url,baseRefName,headRefName,state,isDraft,isCrossRepository,mergedAt,closedAt";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    GitHub,
    GitLab,
}

impl Kind {
    /// What the site calls a pull request.
    pub fn short_label(self) -> &'static str {
        if self == Kind::GitHub { "PR" } else { "MR" }
    }

    pub fn label_with_article(self) -> &'static str {
        if self == Kind::GitHub { "a PR" } else { "an MR" }
    }

    fn program(self) -> &'static str {
        if self == Kind::GitHub { "gh" } else { "glab" }
    }

    /// Its `SourceControlProviderKind`.
    pub fn id(self) -> &'static str {
        if self == Kind::GitHub { "github" } else { "gitlab" }
    }

    pub fn label(self) -> &'static str {
        if self == Kind::GitHub { "GitHub" } else { "GitLab" }
    }

    fn install_hint(self) -> &'static str {
        match self {
            Kind::GitHub => "Install the GitHub command-line tool (`gh`) via https://cli.github.com/ or your package manager (for example `brew install gh`).",
            Kind::GitLab => "Install the GitLab command-line tool (`glab`) from https://gitlab.com/gitlab-org/cli or your package manager (for example `brew install glab`).",
        }
    }

    /// The ref the site publishes a pull request's head under.
    pub fn head_ref(self, number: u64) -> String {
        match self {
            Kind::GitHub => format!("refs/pull/{number}/head"),
            Kind::GitLab => format!("refs/merge-requests/{number}/head"),
        }
    }
}

pub struct Host {
    pub kind: Kind,
    program: PathBuf,
    path: Option<OsString>,
    cwd: PathBuf,
}

/// A pull request as the site lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Pull {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub base: String,
    pub head: String,
    /// `open`, `closed` or `merged`.
    pub state: &'static str,
    pub draft: bool,
    pub cross_repository: bool,
    /// When it was merged or closed.
    pub ended_at: Option<String>,
}

impl Pull {
    fn read(kind: Kind, value: &Value) -> Option<Pull> {
        let text = |github: &str, gitlab: &str| value[if kind == Kind::GitHub { github } else { gitlab }].as_str().map(str::to_owned);
        let state = match value["state"].as_str()?.to_ascii_lowercase().as_str() {
            "open" | "opened" | "locked" => "open",
            "merged" => "merged",
            _ => "closed",
        };
        Some(Pull {
            number: value[if kind == Kind::GitHub { "number" } else { "iid" }].as_u64()?,
            title: text("title", "title")?,
            url: text("url", "web_url")?,
            base: text("baseRefName", "target_branch")?,
            head: text("headRefName", "source_branch")?,
            state,
            draft: value["isDraft"] == true || value["draft"] == true,
            cross_repository: value["isCrossRepository"] == true || value["source_project_id"] != value["target_project_id"],
            ended_at: text("mergedAt", "merged_at").or_else(|| text("closedAt", "closed_at")),
        })
    }

    /// The `pr` of a checkout's status.
    pub fn status(&self) -> Value {
        json!({ "number": self.number, "title": self.title, "url": self.url, "baseRef": self.base, "headRef": self.head, "state": self.state, "isDraft": self.draft })
    }

    /// The pull request of `git.resolvePullRequest`.
    pub fn resolved(&self) -> Value {
        json!({ "number": self.number, "title": self.title, "url": self.url, "baseBranch": self.base, "headBranch": self.head, "state": self.state })
    }
}

/// Runs a site's tool. Err says why it could not run; the exit code is the caller's to read.
async fn run_tool(program: &Path, path: Option<&OsString>, cwd: &Path, args: &[&str], stdin: Option<&str>, timeout: Duration) -> Result<std::process::Output, String> {
    let name = program.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut command = crate::process::background(program);
    command
        .args(args)
        .current_dir(cwd)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GLAB_NO_PROMPT", "1")
        .env("NO_COLOR", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(path) = path {
        command.env("PATH", path);
    }
    let work = async {
        let mut child = command.spawn()?;
        let input = child.stdin.take();
        let feed = async {
            if let (Some(mut input), Some(text)) = (input, stdin) {
                let _ = input.write_all(text.as_bytes()).await;
            }
        };
        tokio::join!(feed, child.wait_with_output()).1
    };
    match tokio::time::timeout(timeout, work).await {
        Ok(result) => result.map_err(|e| format!("Could not run {name}: {e}")),
        Err(_) => Err(format!("{name} took too long to answer.")),
    }
}

/// The tool in the folder the server was given for them, else on the login `PATH`.
async fn find(state: &State, kind: Kind) -> Option<(PathBuf, Option<OsString>)> {
    let path = agent::login_path().await;
    let given = state.options.tools_dir.as_ref().map(|dir| dir.clone().into_os_string());
    let found = agent::find_program(given.as_ref(), kind.program()).or_else(|| agent::find_program(path.as_ref(), kind.program()))?;
    Some((found, path))
}

impl Host {
    /// The site of the checkout's `remote` (else its primary one).
    pub async fn of(state: &State, cwd: &Path, remote: Option<&str>) -> Result<Host, String> {
        let remotes = Remotes::read(cwd).await;
        let named = remote.and_then(|name| remotes.names.iter().find(|(n, _)| n == name)).or(remotes.primary());
        let site = match named {
            Some((_, url)) => hosting(url).await,
            None => return Err("This repository has no remote.".to_owned()),
        };
        let kind = match site.as_ref().and_then(|site| site["kind"].as_str()) {
            Some("github") => Kind::GitHub,
            Some("gitlab") => Kind::GitLab,
            _ => return Err("Pull requests need a GitHub or GitLab remote. For a self-hosted GitLab, sign in with `glab auth login` first.".to_owned()),
        };
        Host::tool(state, kind, cwd).await
    }

    /// The site itself, whatever remotes the folder has.
    pub async fn tool(state: &State, kind: Kind, cwd: &Path) -> Result<Host, String> {
        let (program, path) = find(state, kind).await.ok_or_else(|| kind.install_hint().to_owned())?;
        Ok(Host { kind, program, path, cwd: cwd.to_owned() })
    }

    /// The hosts this `glab` is signed in to.
    pub async fn gitlab_accounts(&self) -> Vec<String> {
        let Ok(output) = run_tool(&self.program, self.path.as_ref(), &self.cwd, &["auth", "status"], None, Duration::from_secs(5)).await else { return Vec::new() };
        let text = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        gitlab_accounts(&text).into_iter().filter(|(_, account)| account.is_some()).map(|(host, _)| host).collect()
    }

    pub async fn run(&self, args: &[&str], stdin: Option<&str>) -> Result<String, String> {
        let output = run_tool(&self.program, self.path.as_ref(), &self.cwd, args, stdin, TIMEOUT).await?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let said: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).take(4).collect();
        Err(if said.is_empty() { format!("{} failed.", self.kind.program()) } else { said.join("\n") })
    }

    pub fn decode(&self, text: &str) -> Result<Value, String> {
        serde_json::from_str(text).map_err(|_| format!("{} gave an answer Zerux could not read.", self.kind.program()))
    }

    /// The pull requests whose head is `branch`, newest first.
    pub async fn pulls(&self, branch: &str) -> Result<Vec<Pull>, String> {
        let text = match self.kind {
            Kind::GitHub => self.run(&["pr", "list", "--head", branch, "--state", "all", "--limit", "20", "--json", PR_FIELDS], None).await?,
            Kind::GitLab => self.run(&["mr", "list", "--source-branch", branch, "--all", "--per-page", "20", "--output", "json"], None).await?,
        };
        if text.trim().is_empty() {
            return Ok(Vec::new());
        }
        // A fork's branch of the same name is someone else's.
        Ok(self.decode(&text)?.as_array().into_iter().flatten().filter_map(|v| Pull::read(self.kind, v)).filter(|p| !p.cross_repository).collect())
    }

    pub async fn open_pull(&self, branch: &str) -> Result<Option<Pull>, String> {
        Ok(self.pulls(branch).await?.into_iter().find(|p| p.state == "open"))
    }

    /// The pull request a number, `#number` or link names.
    pub async fn view(&self, reference: &str) -> Result<Pull, String> {
        let reference = reference.trim().trim_start_matches(['#', '!']);
        let text = match self.kind {
            Kind::GitHub => self.run(&["pr", "view", "--json", PR_FIELDS, "--", reference], None).await?,
            Kind::GitLab => self.run(&["mr", "view", "--output", "json", "--", reference], None).await?,
        };
        Pull::read(self.kind, &self.decode(&text)?).ok_or_else(|| format!("{} gave an answer Zerux could not read.", self.kind.program()))
    }

    /// Opens a pull request and returns its number and link.
    pub async fn create(&self, base: &str, head: &str, title: &str, body: &str) -> Result<(u64, String), String> {
        let created = match self.kind {
            Kind::GitHub => {
                let text = self.run(&["pr", "create", "--base", base, "--head", head, "--title", title, "--body-file", "-"], Some(body)).await?;
                let url = text.lines().rev().map(str::trim).find(|l| l.starts_with("http")).map(str::to_owned);
                url.and_then(|url| Some((url.rsplit('/').next()?.parse().ok()?, url)))
            }
            Kind::GitLab => {
                let fields = [format!("source_branch={head}"), format!("target_branch={base}"), format!("title={title}")];
                let args = [
                    "api", "--method", "POST", "projects/:fullpath/merge_requests", "--raw-field", &fields[0], "--raw-field", &fields[1], "--raw-field", &fields[2], "--field", "description=@-",
                ];
                let value = self.decode(&self.run(&args, Some(body)).await?)?;
                value["iid"].as_u64().zip(value["web_url"].as_str().map(str::to_owned))
            }
        };
        created.ok_or_else(|| format!("The {} was opened, but its link could not be read.", self.kind.short_label()))
    }

    /// Checks the pull request out in the checkout, as `gh pr checkout` does.
    pub async fn checkout(&self, number: u64) -> Result<(), String> {
        let command = if self.kind == Kind::GitHub { "pr" } else { "mr" };
        self.run(&[command, "checkout", &number.to_string()], None).await.map(drop)
    }
}

/// `glab auth status`: each host starts a block at the margin.
fn gitlab_accounts(text: &str) -> Vec<(String, Option<String>)> {
    let mut hosts: Vec<(String, Option<String>)> = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        if !line.starts_with(char::is_whitespace) {
            let name = line.trim().trim_end_matches(':');
            if name.contains('.') && !name.contains(char::is_whitespace) {
                hosts.push((name.to_ascii_lowercase(), None));
            }
        } else if let (Some((_, rest)), Some(host)) = (line.split_once("Logged in to "), hosts.last_mut()) {
            host.1 = rest.split_once(" as ").and_then(|(_, account)| account.split_whitespace().next()).map(str::to_owned);
        }
    }
    hosts
}

/// The hosts the user's `glab` is signed in to, asked once.
pub async fn gitlab_hosts() -> &'static HashSet<String> {
    static HOSTS: OnceCell<HashSet<String>> = OnceCell::const_new();
    HOSTS
        .get_or_init(|| async {
            let path = agent::login_path().await;
            let Some(program) = agent::find_program(path.as_ref(), "glab") else { return HashSet::new() };
            let Ok(output) = run_tool(&program, path.as_ref(), &std::env::temp_dir(), &["auth", "status"], None, Duration::from_secs(5)).await else { return HashSet::new() };
            // Newer versions write to stdout, older ones to stderr.
            let text = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            gitlab_accounts(&text).into_iter().filter(|(_, account)| account.is_some()).map(|(host, _)| host).collect()
        })
        .await
}

/// Effect's `Option` on the wire.
fn option(value: Option<impl Into<String>>) -> Value {
    match value.map(Into::into).filter(|v: &String| !v.is_empty()) {
        Some(value) => json!({ "_tag": "Some", "value": value }),
        None => json!({ "_tag": "None" }),
    }
}

async fn discover_site(state: &State, kind: Kind, cwd: &Path) -> Value {
    let none = || option(None::<String>);
    let mut item = json!({ "kind": kind.label().to_ascii_lowercase(), "label": kind.label(), "executable": kind.program(), "installHint": kind.install_hint(), "detail": none() });
    let Some((program, path)) = find(state, kind).await else {
        item["status"] = json!("missing");
        item["version"] = none();
        item["auth"] = json!({ "status": "unknown", "account": none(), "host": none(), "detail": none() });
        return item;
    };
    let tool = Program { binary: program.clone(), env: path.iter().map(|path| ("PATH".to_owned(), path.clone())).collect(), args: Vec::new() };
    let auth_args: &[&str] = if kind == Kind::GitHub { &["auth", "status", "--json", "hosts"] } else { &["auth", "status"] };
    let (version, auth) = tokio::join!(agent::version(&tool), run_tool(&program, path.as_ref(), cwd, auth_args, None, Duration::from_secs(15)));
    item["status"] = json!("available");
    item["version"] = option(version);
    let accounts: Vec<(String, String, bool)> = match (&auth, kind) {
        (Err(_), _) => Vec::new(),
        (Ok(output), Kind::GitHub) => {
            let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
            let hosts = value["hosts"].as_object().cloned().unwrap_or_default();
            let entries = hosts.values().filter_map(Value::as_array).flatten().filter(|a| a["state"] == "success");
            entries.filter_map(|a| Some((a["host"].as_str()?.to_owned(), a["login"].as_str()?.to_owned(), a["active"] == true))).collect()
        }
        (Ok(output), Kind::GitLab) => {
            let text = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            gitlab_accounts(&text).into_iter().filter_map(|(host, account)| Some((host, account?, true))).collect()
        }
    };
    let active = accounts.iter().find(|a| a.2).or(accounts.first());
    let detail = match (&auth, active) {
        (_, Some(_)) => None,
        (Err(error), None) => Some(error.clone()),
        (Ok(_), None) => Some(format!("Run `{} auth login` to sign in to {}.", kind.program(), kind.label())),
    };
    let status = if active.is_some() { "authenticated" } else if auth.is_err() { "unknown" } else { "unauthenticated" };
    item["auth"] = json!({
        "status": status,
        "account": option(active.map(|a| a.1.as_str())),
        "host": option(active.map(|a| a.0.as_str())),
        "detail": option(detail),
        "accounts": accounts.iter().map(|(host, account, active)| json!({ "host": host, "account": account, "active": active, "authenticated": true })).collect::<Vec<_>>(),
    });
    item
}

/// `server.discoverSourceControl`: git, and the sites' tools with their sign-in.
pub async fn discover(state: &State) -> Value {
    let cwd = &state.options.cwd;
    let (version, github, gitlab) = tokio::join!(git::read(cwd, &["--version"]), discover_site(state, Kind::GitHub, cwd), discover_site(state, Kind::GitLab, cwd));
    json!({
        "versionControlSystems": [{
            "kind": "git",
            "implemented": true,
            "label": "Git",
            "executable": "git",
            "status": if version.is_some() { "available" } else { "missing" },
            "version": option(version.as_deref().and_then(|v| v.split_whitespace().find(|w| w.starts_with(|c: char| c.is_ascii_digit())))),
            "installHint": "Install Git from https://git-scm.com/downloads or with your package manager.",
            "detail": option(None::<String>),
        }],
        "sourceControlProviders": [github, gitlab],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glab_hosts_are_read_with_their_account() {
        let text = "gitlab.com\n  x gitlab.com: API call failed: 401\ngit.example.vn\n  ✓ Logged in to git.example.vn as thang (keyring)\n  ✓ Git operations configured\n";
        assert_eq!(gitlab_accounts(text), [("gitlab.com".to_owned(), None), ("git.example.vn".to_owned(), Some("thang".to_owned()))]);
    }

    #[test]
    fn both_sites_pull_requests_read_the_same() {
        let github = json!({ "number": 7, "title": "T", "url": "u", "baseRefName": "main", "headRefName": "f", "state": "MERGED", "isDraft": false, "isCrossRepository": false });
        let gitlab = json!({ "iid": 7, "title": "T", "web_url": "u", "target_branch": "main", "source_branch": "f", "state": "merged", "draft": false, "source_project_id": 3, "target_project_id": 3 });
        assert_eq!(Pull::read(Kind::GitHub, &github), Pull::read(Kind::GitLab, &gitlab));
        assert_eq!(Pull::read(Kind::GitHub, &github).unwrap().state, "merged");
        let fork = json!({ "iid": 8, "title": "T", "web_url": "u", "target_branch": "main", "source_branch": "f", "state": "opened", "source_project_id": 4, "target_project_id": 3 });
        let fork = Pull::read(Kind::GitLab, &fork).unwrap();
        assert_eq!((fork.state, fork.cross_repository), ("open", true));
    }
}
