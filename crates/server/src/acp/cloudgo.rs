//! Signing OMP in to the CloudGO AI Gateway. The team tool `ckit` teaches OMP the gateway, with
//! an extension that it keeps current, and sets OMP up the way the team runs it. The gateway's
//! address is given out with the key and is no part of these sources.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use super::{Instance, cloudgo_vpn};
use super::rpc::Launch;
use crate::sign_in::Answer;
use crate::{State, instances, usage_limits};

pub const METHOD: &str = "cloudgo";
/// What the extension calls the gateway's two halves, by which OMP lists their models.
pub const VENDORS: [(&str, &str); 2] = [("cloudgo-cc", "CloudGO (Claude)"), ("cloudgo-cx", "CloudGO (Codex)")];

const CLAUDE_PATH: &str = "/claude/v1";
const EXTENSION: &str = ".omp/agent/extensions/cloudgo-gateway.ts";
const CHECK_WAIT: Duration = Duration::from_secs(20);
const IMPORT_WAIT: Duration = Duration::from_secs(30);

/// Installs or updates ckit, then sets OMP up unless an earlier run did: the hook is
/// what `ckit harness global` leaves. ckit fetches with git, which a new Mac only has a stub of.
#[cfg(unix)]
const SET_UP: &str = r#"set -e
if [ "$(uname)" = Darwin ] && ! xcode-select -p >/dev/null 2>&1; then
  xcode-select --install || true
  echo "Install the Command Line Tools in the dialog that opened, then sign in again."
  exit 1
fi
if command -v ckit >/dev/null 2>&1; then
  ckit up
else
  curl -fsSL https://raw.githubusercontent.com/dante241/ckit_agent/main/install.sh | sh
fi
if [ ! -f "$HOME/.omp/agent/hooks/pre/ckit-recall.ts" ]; then
  ckit setup --no-profile
  ckit harness global
fi
if [ -n "${CKIT_GATEWAY_URL:-}" ]; then
  ckit harness gateway url "$CKIT_GATEWAY_URL"
fi
"#;

#[cfg(windows)]
const SET_UP: &str = r#"$ErrorActionPreference = 'Stop'
function Run { & $args[0] @($args | Select-Object -Skip 1); if ($LASTEXITCODE) { exit $LASTEXITCODE } }
if (-not (Get-Command git -ErrorAction SilentlyContinue)) {
  Write-Host 'Install Git for Windows from https://git-scm.com, then sign in again.'
  exit 1
}
if (Get-Command ckit -ErrorAction SilentlyContinue) {
  Run ckit up
} else {
  Invoke-RestMethod https://raw.githubusercontent.com/dante241/ckit_agent/main/install.ps1 | Invoke-Expression
}
if (-not (Test-Path "$HOME\.omp\agent\hooks\pre\ckit-recall.ts")) {
  Run ckit setup --no-profile
  Run ckit harness global
}
if ($env:CKIT_GATEWAY_URL) {
  Run ckit harness gateway url $env:CKIT_GATEWAY_URL
}
"#;

/// Where ckit's installer puts it.
fn ckit_folder(home: &Path) -> PathBuf {
    match std::env::var_os("LOCALAPPDATA").filter(|_| cfg!(windows)) {
        Some(local) => PathBuf::from(local).join("Programs").join("ckit"),
        None => home.join(".local/bin"),
    }
}

/// Whether the model `slug` of OMP's runs on the gateway.
pub fn serves(slug: &Value) -> bool {
    slug.as_str().and_then(|slug| slug.split_once('/')).is_some_and(|(vendor, _)| VENDORS.iter().any(|(id, _)| *id == vendor))
}

fn home(env: &[(String, OsString)]) -> Option<PathBuf> {
    env.iter().rev().find(|(name, _)| name == "HOME").map(|(_, value)| value.clone()).map(PathBuf::from).or_else(|| Some(crate::paths::home()))
}

/// ckit, where its installer puts it, if it has set OMP up for the gateway.
pub fn ckit(env: &[(String, OsString)]) -> Option<PathBuf> {
    let home = home(env)?;
    Some(ckit_folder(&home).join(format!("ckit{}", std::env::consts::EXE_SUFFIX))).filter(|ckit| ckit.is_file() && home.join(EXTENSION).is_file())
}

/// The gateway's address in the extension ckit wrote.
fn written_address(extension: &str) -> Option<&str> {
    let line = extension.lines().find(|line| line.starts_with("const GATEWAY = "))?;
    line.split('"').nth(1).filter(|address| address.starts_with("http"))
}

/// The gateway's root, from what the user typed.
fn address(typed: &str) -> Result<String, String> {
    let typed = typed.trim().trim_end_matches('/');
    let typed = typed.strip_suffix(CLAUDE_PATH).unwrap_or(typed);
    let url = url::Url::parse(typed).map_err(|_| "Enter the gateway address as you were given it, starting with https://.".to_owned())?;
    // The key goes along with every request.
    if url.scheme() != "https" && !matches!(url.host_str(), Some("127.0.0.1" | "localhost")) {
        return Err("The gateway address must start with https://.".to_owned());
    }
    Ok(typed.to_owned())
}

/// What the gateway answers at `path` to someone with `key`.
async fn ask(address: &str, path: &str, key: &str, proxy: Option<&str>) -> Result<reqwest::Response, String> {
    let mut client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(CHECK_WAIT);
    if let Some(proxy) = proxy {
        client = client.proxy(reqwest::Proxy::all(proxy).map_err(|error| error.to_string())?);
    }
    let client = client.build().map_err(|error| error.to_string())?;
    let asked = client.get(format!("{address}{CLAUDE_PATH}/{path}")).bearer_auth(key).header("x-api-key", key).send().await;
    let answer = asked.map_err(|error| format!("Could not reach the gateway: {}", error.without_url()))?;
    match answer.status().as_u16() {
        200..=299 => Ok(answer),
        401 | 403 => Err("The gateway rejected this key. Check it and try again.".to_owned()),
        code => Err(format!("The gateway answered with an error (HTTP {code}). Check its address and try again.")),
    }
}

/// Sends an OMP that runs with `env` to the gateway by the company's VPN where it does not answer
/// directly, once the user gave a VPN key.
pub async fn route(state: &State, env: &mut Vec<(String, OsString)>, args: &mut Vec<String>) {
    let Some(home) = home(env) else { return };
    let Ok(extension) = tokio::fs::read_to_string(home.join(EXTENSION)).await else { return };
    let Some(address) = written_address(&extension) else { return };
    let data_dir = &state.options.data_dir;
    let Some(proxy) = state.acp.gateway_proxies.get(data_dir, address, None).await else { return };
    if let Some((variables, extension)) = cloudgo_vpn::for_omp(data_dir, address, &proxy) {
        env.extend(variables.map(|(name, value)| (name, value.into())));
        args.extend(extension);
    }
}

/// How much of the key's budget is used, by the key OMP is signed in with. None without the
/// gateway, or when the key has no budget.
pub async fn limits(state: &State, id: &str) -> Option<Value> {
    let program = instances::program(state, id).await.ok()?;
    let extension = tokio::fs::read_to_string(home(&program.env)?.join(EXTENSION)).await.ok()?;
    let address = written_address(&extension)?;
    let mut command = program.command();
    command.args(["auth", "export"]).current_dir(std::env::temp_dir()).stdin(Stdio::null()).kill_on_drop(true);
    let output = tokio::time::timeout(IMPORT_WAIT, command.output()).await.ok().and_then(Result::ok);
    let Some(kept) = output.and_then(|output| serde_json::from_slice::<Value>(&output.stdout).ok()) else {
        return Some(usage_limits::unavailable("probeFailed", Some("OMP did not tell which key it is signed in with.")));
    };
    let key = kept["credentials"].as_array()?.iter().find(|kept| VENDORS.iter().any(|(vendor, _)| kept["provider"] == *vendor))?["credential"]["key"].as_str()?;
    let proxy = state.acp.gateway_proxies.get(&state.options.data_dir, address, None).await;
    let read = async { ask(address, "quota", key, proxy.as_deref()).await?.json().await.map_err(|_| "The gateway did not return usable quota information.".to_owned()) };
    match read.await {
        Ok(quota) => usage_limits::cloudgo(&quota, VENDORS.map(|(vendor, _)| vendor)),
        Err(error) => Some(usage_limits::unavailable("probeFailed", Some(&error))),
    }
}

/// Gives OMP the key through its own import, off the command line where others could read it.
async fn import(launch: &Launch, key: &str) -> Result<(), String> {
    let credentials: Vec<Value> = VENDORS.iter().map(|(id, _)| json!({ "provider": id, "credential": { "type": "api_key", "key": key, "source": "login" } })).collect();
    let mut command = crate::process::background(&launch.binary);
    command.args(["auth", "import", "-"]).envs(launch.env.iter().map(|(name, value)| (name, value)));
    command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    let run = async {
        let mut child = command.spawn()?;
        if let Some(mut input) = child.stdin.take() {
            input.write_all(json!({ "version": 1, "credentials": credentials }).to_string().as_bytes()).await?;
        }
        child.wait_with_output().await
    };
    let done = tokio::time::timeout(IMPORT_WAIT, run).await.map_err(|_| "OMP took too long to save the key.".to_owned())?;
    let done = done.map_err(|error| format!("OMP could not save the key: {error}"))?;
    if done.status.success() { Ok(()) } else { Err(format!("OMP could not save the key: {}", String::from_utf8_lossy(&done.stderr).trim())) }
}

/// The command that sets ckit up, with this OMP the one it finds.
fn set_up(launch: &Launch, home: &Path, address: Option<&str>) -> Launch {
    let mut env = launch.env.clone();
    let path = env.iter().rev().find(|(name, _)| name == "PATH").map(|(_, path)| path.clone()).or_else(|| std::env::var_os("PATH")).unwrap_or_default();
    let first = launch.binary.parent().map(Path::to_owned).into_iter().chain([ckit_folder(home), home.join(".local/bin"), home.join(".bun/bin")]);
    if let Ok(path) = std::env::join_paths(first.chain(std::env::split_paths(&path))) {
        env.push(("PATH".to_owned(), path));
    }
    if let Some(address) = address {
        env.push(("CKIT_GATEWAY_URL".to_owned(), address.into()));
    }
    if cfg!(windows) {
        return Launch { binary: "powershell.exe".into(), args: crate::process::powershell(SET_UP), env };
    }
    Launch { binary: "/bin/sh".into(), args: vec!["-c".to_owned(), SET_UP.to_owned()], env }
}

/// Asks for the key, tries it, and gives it to an OMP that ckit has set up. `run` shows a command
/// to the user in the flow's terminal.
pub async fn login(state: &State, acp: &Instance, flow_id: &str, launch: &Launch, run: impl AsyncFnOnce(Launch) -> Result<(), String>) -> Result<(), String> {
    let home = home(&launch.env).ok_or("Could not find your home folder.")?;
    let extension = tokio::fs::read_to_string(home.join(EXTENSION)).await.unwrap_or_default();
    let known = written_address(&extension);
    let mut fields = vec![json!({ "name": "key", "label": "CloudGO AI Gateway key", "secret": true }), json!({ "name": "vpn", "label": "VPN key (ss://…), to use the gateway outside the company network. Optional.", "secret": true })];
    if known.is_none() {
        fields.insert(0, json!({ "name": "address", "label": "Gateway address (https://…/llm)", "secret": false }));
    }
    let answer = acp.auth.wait(flow_id, None, json!({ "type": "credentials", "id": "gateway", "fields": fields }));
    let Ok(Answer::Response(answer)) = answer.await else { return Err("Cancelled.".to_owned()) };
    let value = |name: &str| answer["values"][name].as_str().map(str::trim).unwrap_or_default();
    let key = value("key");
    if key.is_empty() {
        return Err("Enter your gateway key.".to_owned());
    }
    let typed = if known.is_none() { Some(address(value("address"))?) } else { None };
    let address = typed.as_deref().or(known).unwrap_or_default();
    let data_dir = &state.options.data_dir;
    // An empty field keeps the VPN key of an earlier sign-in.
    let vpn = Some(value("vpn")).filter(|vpn| !vpn.is_empty());
    let trial = match vpn {
        Some(vpn) => cloudgo_vpn::trial(address, vpn).await?,
        None => None,
    };
    let proxy = state.acp.gateway_proxies.get(data_dir, address, vpn).await;
    ask(address, "models", key, proxy.as_deref()).await?;
    if let Some(trial) = trial {
        ask(address, "models", key, Some(&trial)).await.map_err(|_| "The gateway does not answer through this VPN key. Check the key, or leave it empty.".to_owned())?;
    }
    if let Some(vpn) = vpn {
        cloudgo_vpn::save(data_dir, vpn)?;
    }
    run(set_up(launch, &home, typed.as_deref())).await?;
    import(launch, key).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_is_the_root_of_the_gateway() {
        assert_eq!(address(" https://ai.test/llm/ ").unwrap(), "https://ai.test/llm");
        assert_eq!(address("https://ai.test/llm/claude/v1").unwrap(), "https://ai.test/llm");
        assert!(address("http://ai.test/llm").is_err(), "the key would go in the clear");
        assert!(address("ai.test/llm").is_err());
        assert!(address("").is_err());
        assert_eq!(written_address("// x\nconst GATEWAY = \"https://ai.test/llm\";\n"), Some("https://ai.test/llm"));
        assert_eq!(written_address("const GATEWAY = \"__URL__\";"), None);
    }
}
