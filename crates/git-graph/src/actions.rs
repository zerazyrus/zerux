//! `zerux:gitGraph:action`: port of `git-graph-actions.ts`.

use serde_json::Value;

use crate::git::git;
use crate::js;

struct GitCommand {
    args: Vec<String>,
    allow_fail: bool,
}

fn cmd(args: Vec<String>) -> GitCommand {
    GitCommand { args, allow_fail: false }
}

fn s(value: &str) -> String {
    value.to_string()
}

fn not_a_function(method: &str) -> String {
    format!("value.{method} is not a function")
}

/// The renderer sends strings; anything else fails the way the TS validators would.
fn require_str<'a>(value: Option<&'a Value>, invalid: &str, method: &str) -> Result<&'a str, String> {
    match value {
        Some(Value::String(v)) => Ok(v),
        other if !js::truthy(other) => Err(format!("{invalid}: {}", js::to_string(other))),
        Some(_) => Err(not_a_function(method)),
        None => unreachable!("missing values are falsy"),
    }
}

pub fn require_ref_arg(value: Option<&Value>, label: &str) -> Result<String, String> {
    let invalid = format!("Invalid {label}");
    let v = require_str(value, &invalid, "startsWith")?;
    let bad_char = v.chars().any(|c| {
        js::is_js_whitespace(c) || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
    });
    if v.is_empty() || v.starts_with('-') || js::utf16_len(v) > 255 || bad_char {
        return Err(format!("{invalid}: {v}"));
    }
    Ok(v.into())
}

pub fn require_commit_arg(value: Option<&Value>) -> Result<String, String> {
    let v = js::to_string(value);
    let ok = (7..=64).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_hexdigit());
    if !ok {
        return Err(format!("Invalid commit: {v}"));
    }
    Ok(v)
}

fn has_control_char(value: &str) -> bool {
    value.encode_utf16().any(|c| c < 0x20 || c == 0x7f)
}

fn require_url_arg(value: Option<&Value>) -> Result<String, String> {
    let v = require_str(value, "Invalid remote URL", "startsWith")?;
    if v.is_empty()
        || v.starts_with('-')
        || js::utf16_len(v) > 2048
        || v.chars().any(js::is_js_whitespace)
        || has_control_char(v)
    {
        return Err(format!("Invalid remote URL: {v}"));
    }
    Ok(v.into())
}

fn require_config_value(value: Option<&Value>, label: &str) -> Result<String, String> {
    let Some(Value::String(v)) = value else {
        return Err(match value {
            None => "Cannot read properties of undefined (reading 'trim')".into(),
            Some(Value::Null) => "Cannot read properties of null (reading 'trim')".into(),
            Some(_) => not_a_function("trim"),
        });
    };
    let trimmed = js::trim(v);
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || js::utf16_len(trimmed) > 256
        || has_control_char(trimmed)
    {
        return Err(format!("Invalid {label}: {v}"));
    }
    Ok(trimmed.into())
}

fn scope_flag(scope: Option<&Value>) -> Result<String, String> {
    match scope.and_then(Value::as_str) {
        Some(scope @ ("local" | "global")) => Ok(format!("--{scope}")),
        _ => Err(format!("Invalid config scope: {}", js::to_string(scope))),
    }
}

fn mainline_args(mainline: Option<&Value>) -> Result<Vec<String>, String> {
    let Some(value) = mainline else { return Ok(Vec::new()) };
    let n = match value {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        _ => f64::NAN,
    };
    if !n.is_finite() || n != n.trunc() || n < 1.0 {
        return Err(format!("Invalid mainline: {}", js::to_string(Some(value))));
    }
    Ok(vec![s("-m"), js::number_to_string(n)])
}

async fn local_branch_exists(cwd: &str, name: &str) -> bool {
    let args = vec![s("rev-parse"), s("--verify"), s("--quiet"), format!("refs/heads/{name}")];
    git(&args, cwd).await.is_ok()
}

fn read_prop<'a>(action: &'a Value, key: &str) -> Option<&'a Value> {
    action.get(key)
}

async fn action_commands(cwd: &str, action: &Value) -> Result<Vec<GitCommand>, String> {
    if action.is_null() {
        return Err("Cannot read properties of null (reading 'kind')".into());
    }
    let p = |key: &str| read_prop(action, key);
    let kind = p("kind").and_then(Value::as_str).unwrap_or("");
    Ok(match kind {
        "checkout" => vec![cmd(vec![s("checkout"), require_ref_arg(p("ref"), "ref")?, s("--")])],
        "checkoutRemoteBranch" => {
            let local_name = require_ref_arg(p("localName"), "branch name")?;
            if local_branch_exists(cwd, &local_name).await {
                vec![cmd(vec![s("checkout"), local_name, s("--")])]
            } else {
                let remote = require_ref_arg(p("remoteBranch"), "remote branch")?;
                vec![cmd(vec![s("checkout"), s("-b"), local_name, s("--track"), remote])]
            }
        }
        "createBranch" => {
            let name = require_ref_arg(p("name"), "branch name")?;
            let start = require_ref_arg(p("startPoint"), "start point")?;
            vec![cmd(if js::truthy(p("checkout")) {
                vec![s("checkout"), s("-b"), name, start]
            } else {
                vec![s("branch"), name, start]
            })]
        }
        "deleteBranch" => {
            let flag = if js::truthy(p("force")) { "-D" } else { "-d" };
            vec![cmd(vec![s("branch"), s(flag), require_ref_arg(p("name"), "branch name")?])]
        }
        "merge" => vec![cmd(vec![s("merge"), s("--no-edit"), require_ref_arg(p("ref"), "ref")?])],
        "cherryPick" => {
            let mut args = vec![s("cherry-pick")];
            args.extend(mainline_args(p("mainline"))?);
            args.push(require_commit_arg(p("commit"))?);
            vec![cmd(args)]
        }
        "revert" => {
            let mut args = vec![s("revert"), s("--no-edit")];
            args.extend(mainline_args(p("mainline"))?);
            args.push(require_commit_arg(p("commit"))?);
            vec![cmd(args)]
        }
        "reset" => {
            let mode = match p("mode").and_then(Value::as_str) {
                Some(mode @ ("soft" | "mixed" | "hard")) => mode,
                _ => return Err(format!("Invalid reset mode: {}", js::to_string(p("mode")))),
            };
            vec![cmd(vec![s("reset"), format!("--{mode}"), require_commit_arg(p("commit"))?])]
        }
        "fetch" => vec![cmd(vec![s("fetch"), s("--all")])],
        "stash" => {
            let selector = js::to_string(p("selector"));
            let valid = selector
                .strip_prefix("stash@{")
                .and_then(|rest| rest.strip_suffix('}'))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            if !valid {
                return Err(format!("Invalid stash: {}", js::to_string(p("selector"))));
            }
            let operation = match p("operation").and_then(Value::as_str) {
                Some(op @ ("apply" | "pop" | "drop")) => op,
                _ => {
                    return Err(format!(
                        "Invalid stash operation: {}",
                        js::to_string(p("operation"))
                    ));
                }
            };
            vec![cmd(vec![s("stash"), s(operation), selector])]
        }
        "setUser" => {
            let flag = scope_flag(p("scope"))?;
            let name = require_config_value(p("name"), "user name")?;
            let email = require_config_value(p("email"), "user email")?;
            vec![
                cmd(vec![s("config"), flag.clone(), s("user.name"), name]),
                cmd(vec![s("config"), flag, s("user.email"), email]),
            ]
        }
        "unsetUser" => {
            let flag = scope_flag(p("scope"))?;
            // Exit 5 means the key was never set in that scope; nothing to remove.
            vec![
                GitCommand {
                    args: vec![s("config"), flag.clone(), s("--unset-all"), s("user.name")],
                    allow_fail: true,
                },
                GitCommand {
                    args: vec![s("config"), flag, s("--unset-all"), s("user.email")],
                    allow_fail: true,
                },
            ]
        }
        "addRemote" => {
            let name = require_ref_arg(p("name"), "remote name")?;
            let fetch_url = require_url_arg(p("fetchUrl"))?;
            let mut commands = vec![cmd(vec![s("remote"), s("add"), name.clone(), fetch_url])];
            let push_url = p("pushUrl");
            if js::truthy(push_url) && push_url != p("fetchUrl") {
                commands.push(cmd(vec![
                    s("remote"),
                    s("set-url"),
                    s("--push"),
                    name,
                    require_url_arg(push_url)?,
                ]));
            }
            commands
        }
        "editRemote" => {
            let name = require_ref_arg(p("name"), "remote name")?;
            let new_name = require_ref_arg(p("newName"), "remote name")?;
            let mut commands = Vec::new();
            if new_name != name {
                commands.push(cmd(vec![s("remote"), s("rename"), name, new_name.clone()]));
            }
            let fetch_url = require_url_arg(p("fetchUrl"))?;
            commands.push(cmd(vec![s("remote"), s("set-url"), new_name.clone(), fetch_url]));
            let push = if js::truthy(p("pushUrl")) { p("pushUrl") } else { p("fetchUrl") };
            let push_url = require_url_arg(push)?;
            commands.push(cmd(vec![s("remote"), s("set-url"), s("--push"), new_name, push_url]));
            commands
        }
        "deleteRemote" => {
            vec![cmd(vec![s("remote"), s("remove"), require_ref_arg(p("name"), "remote name")?])]
        }
        "fetchRemote" => {
            let mut args = vec![s("fetch")];
            if js::truthy(p("prune")) {
                args.push(s("--prune"));
            }
            args.push(require_ref_arg(p("name"), "remote name")?);
            vec![cmd(args)]
        }
        "pruneRemote" => {
            vec![cmd(vec![s("remote"), s("prune"), require_ref_arg(p("name"), "remote name")?])]
        }
        "renameBranch" => {
            let name = require_ref_arg(p("name"), "branch name")?;
            let new_name = require_ref_arg(p("newName"), "branch name")?;
            vec![cmd(vec![s("branch"), s("-m"), name, new_name])]
        }
        "rebase" => vec![cmd(vec![s("rebase"), require_ref_arg(p("ref"), "ref")?])],
        "createTag" => {
            let name = require_ref_arg(p("name"), "tag name")?;
            let commit = require_commit_arg(p("commit"))?;
            let message = match p("message") {
                Some(Value::String(m)) if !js::trim(m).is_empty() => Some(js::trim(m).to_string()),
                _ => None,
            };
            vec![cmd(match message {
                Some(message) => vec![s("tag"), s("-a"), name, s("-m"), message, commit],
                None => vec![s("tag"), name, commit],
            })]
        }
        "deleteTag" => vec![cmd(vec![s("tag"), s("-d"), require_ref_arg(p("name"), "tag name")?])],
        "push" => {
            let remote = require_ref_arg(p("remote"), "remote name")?;
            let mut args = vec![s("push")];
            if js::truthy(p("setUpstream")) {
                args.push(s("--set-upstream"));
            }
            if js::truthy(p("force")) {
                args.push(s("--force-with-lease"));
            }
            args.push(remote);
            args.push(require_ref_arg(p("ref"), "ref")?);
            vec![cmd(args)]
        }
        "deleteRemoteBranch" => {
            let remote = require_ref_arg(p("remote"), "remote name")?;
            let branch = require_ref_arg(p("branch"), "branch name")?;
            vec![cmd(vec![s("push"), remote, s("--delete"), branch])]
        }
        "pull" => {
            let mut args = vec![s("pull"), s("--no-edit")];
            if js::truthy(p("remote")) {
                args.push(require_ref_arg(p("remote"), "remote name")?);
                args.push(require_ref_arg(p("branch"), "branch name")?);
            }
            vec![cmd(args)]
        }
        // The TS switch falls through to `undefined`, which `for...of` cannot iterate.
        _ => {
            return Err("(intermediate value) is not iterable".into());
        }
    })
}

pub async fn run_git_graph_action(cwd: &str, action: Option<&Value>) -> Result<Value, String> {
    let Some(action) = action else {
        return Err("Cannot read properties of undefined (reading 'kind')".into());
    };
    let mut output: Vec<String> = Vec::new();
    for command in action_commands(cwd, action).await? {
        match git(&command.args, cwd).await {
            Ok(out) => {
                output.push(out.stdout);
                output.push(out.stderr);
            }
            Err(error) if !command.allow_fail => return Err(error),
            Err(_) => {}
        }
    }
    let joined = output.into_iter().filter(|o| !o.is_empty()).collect::<Vec<_>>().join("\n");
    Ok(serde_json::json!({ "output": js::trim(&joined) }))
}
