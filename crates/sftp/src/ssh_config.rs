//! OpenSSH config resolution the app uses: `ssh -G` (`ssh-g-config-resolution.ts`), home/token
//! expansion, and the concrete `Host` aliases of `~/.ssh/config` (`ssh-config-parser.ts`,
//! `ssh-config-include-expander.ts`, `ssh-config-host-picker.ts`).

use crate::ignore::js_trim;
use crate::vscode_import::{normalize_ssh_config_alias, SshAliasRoute};
use crate::vscode_json::home_dir;
use regex::Regex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SSH_G_TIMEOUT: Duration = Duration::from_secs(5);

/// The `ssh -G` fields SFTP uses.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshResolvedConfig {
    pub hostname: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub port: u32,
    pub identity_file: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_agent: Option<String>,
    pub identities_only: bool,
    pub forward_agent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_jump: Option<String>,
}

/// The passwd entry of the current user (OpenSSH reads it rather than HOME).
#[cfg(unix)]
pub fn passwd_user() -> Option<(String, String)> {
    // SAFETY: getpwuid returns a pointer into static storage that we copy out immediately.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() {
            return None;
        }
        let name = std::ffi::CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned();
        let dir = std::ffi::CStr::from_ptr((*pw).pw_dir).to_string_lossy().into_owned();
        Some((name, dir))
    }
}

/// Windows has no passwd file.
#[cfg(windows)]
pub fn passwd_user() -> Option<(String, String)> {
    None
}

#[cfg(unix)]
fn user_id() -> String {
    // SAFETY: getuid has no preconditions.
    unsafe { libc::getuid() }.to_string()
}

#[cfg(windows)]
fn user_id() -> String {
    String::new()
}

#[cfg(windows)]
fn local_hostname() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

#[cfg(unix)]
fn local_hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: buf is valid for its length; gethostname NUL-terminates on success.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0;
    if !ok {
        return String::new();
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

/// `resolveSshConfigHomePath` (POSIX).
pub fn resolve_ssh_config_home_path(filepath: &str) -> String {
    if filepath == "~" {
        return home_dir();
    }
    if let Some(rest) = filepath.strip_prefix("~/").or_else(|| filepath.strip_prefix("~\\")) {
        let parts: Vec<&str> = rest.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
        let mut all = vec![home_dir()];
        all.extend(parts.iter().map(|s| s.to_string()));
        let refs: Vec<&str> = all.iter().map(String::as_str).collect();
        return crate::js::posix_join(&refs);
    }
    filepath.to_owned()
}

/// `expandIdentityFileTokens`: `%x` and `${NAME}` as OpenSSH expands them at connect time.
pub fn expand_identity_file_tokens(value: &str, resolved: &HashMap<String, String>) -> String {
    if !value.contains('%') && !value.contains("${") {
        return value.to_owned();
    }
    let chars: Vec<char> = value.chars().collect();
    let mut expanded = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '$' && chars.get(i + 1) == Some(&'{') {
            let rest: String = chars[i + 2..].iter().collect();
            let Some(end) = rest.find('}') else { return value.to_owned() };
            let name = &rest[..end];
            let Ok(env) = std::env::var(name) else { return value.to_owned() };
            expanded.push_str(&env);
            i += 2 + rest[..end].chars().count() + 1;
            continue;
        }
        if c != '%' {
            expanded.push(c);
            i += 1;
            continue;
        }
        let replacement = match chars.get(i + 1) {
            Some('%') => Some("%".to_owned()),
            Some('d') => Some(passwd_user().map(|(_, d)| d).filter(|d| !d.is_empty()).unwrap_or_else(home_dir)),
            Some('u') => passwd_user().map(|(u, _)| u).filter(|u| !u.is_empty()).or_else(|| std::env::var("USER").ok()),
            Some('i') => Some(user_id()),
            Some('l') => Some(local_hostname()),
            Some('L') => Some(local_hostname().split('.').next().unwrap_or("").to_owned()),
            Some('h') => resolved.get("hostname").cloned(),
            Some('n') => resolved.get("host").cloned(),
            Some('p') => resolved.get("port").cloned(),
            Some('r') => resolved.get("user").cloned(),
            _ => None,
        };
        let Some(replacement) = replacement else { return value.to_owned() };
        expanded.push_str(&replacement);
        i += 2;
    }
    expanded
}

/// `parseSshGOutput`.
pub fn parse_ssh_g_output(stdout: &str) -> SshResolvedConfig {
    let mut map: HashMap<String, String> = HashMap::new();
    let mut raw_identity_files = Vec::new();
    for line in stdout.split('\n') {
        let Some(space) = line.find(' ') else { continue };
        let key = line[..space].to_lowercase();
        let value = js_trim(&line[space + 1..]).to_owned();
        if key == "identityfile" {
            if value.to_lowercase() != "none" {
                raw_identity_files.push(value);
            }
        } else {
            map.insert(key, value);
        }
    }
    let identity_file = raw_identity_files
        .iter()
        .map(|v| resolve_ssh_config_home_path(&expand_identity_file_tokens(v, &map)))
        .collect();
    let non_none = |key: &str| map.get(key).filter(|v| !v.is_empty() && v.as_str() != "none").cloned();
    SshResolvedConfig {
        hostname: map.get("hostname").cloned().unwrap_or_default(),
        user: map.get("user").filter(|u| !u.is_empty()).cloned(),
        port: parse_int_prefix(map.get("port").map_or("22", String::as_str)),
        identity_file,
        identity_agent: map.get("identityagent").filter(|v| !v.is_empty()).map(|v| resolve_ssh_config_home_path(v)),
        identities_only: map.get("identitiesonly").is_some_and(|v| v == "yes"),
        forward_agent: map.get("forwardagent").is_some_and(|v| v == "yes"),
        proxy_command: non_none("proxycommand"),
        proxy_jump: non_none("proxyjump"),
    }
}

/// `Number.parseInt(value, 10)`, with NaN as 0 (every caller treats it as falsy).
fn parse_int_prefix(value: &str) -> u32 {
    let trimmed = value.trim_start();
    let digits: String = trimmed.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or(0)
}

fn ssh_program() -> String {
    std::env::var("ZERUX_SYSTEM_SSH_PATH").ok().filter(|p| !p.is_empty()).unwrap_or_else(|| "ssh".into())
}

fn ssh_g_args_for_host(host: &str) -> Vec<String> {
    let home_config = Path::new(&home_dir()).join(".ssh").join("config");
    let passwd_config = passwd_user().map(|(_, dir)| Path::new(&dir).join(".ssh").join("config"));
    if passwd_config.as_deref() != Some(home_config.as_path()) && home_config.exists() {
        return vec!["-F".into(), home_config.to_string_lossy().into_owned(), "-G".into(), "--".into(), host.into()];
    }
    vec!["-G".into(), "--".into(), host.into()]
}

/// `resolveWithSshG`: None when ssh fails, times out, or is missing.
pub async fn resolve_with_ssh_g(host: &str) -> Option<SshResolvedConfig> {
    let mut command = tokio::process::Command::new(ssh_program());
    command
        .args(ssh_g_args_for_host(host))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(SSH_G_TIMEOUT, command.output()).await.ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    Some(parse_ssh_g_output(&String::from_utf8_lossy(&output.stdout)))
}

// ---------------------------------------------------------------------------------------------
// ~/.ssh/config concrete aliases.

/// `splitOpenSshArguments`.
pub fn split_open_ssh_arguments(input: &str) -> Vec<String> {
    let chars: Vec<char> = input.chars().collect();
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            let next = chars.get(i + 1).copied();
            if matches!(next, Some('"' | '\'' | '\\')) || (quote.is_none() && next == Some(' ')) {
                current.push(next.unwrap());
                i += 2;
                continue;
            }
        }
        let toggles = match quote {
            Some(q) => c == q,
            None => c == '"' || c == '\'',
        };
        if toggles {
            quote = if quote.is_some() { None } else { Some(c) };
            i += 1;
            continue;
        }
        if quote.is_none() && c == '#' && current.is_empty() {
            break;
        }
        if quote.is_none() && c.is_whitespace() {
            if !current.is_empty() {
                args.push(std::mem::take(&mut current));
            }
            i += 1;
            continue;
        }
        current.push(c);
        i += 1;
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

/// `parseSshConfigDirective`.
pub fn parse_ssh_config_directive(line: &str) -> Option<(String, String)> {
    let trimmed = js_trim(line);
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    static RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r"^([^=\s]+)(?:\s*=\s*|\s+)((?s).*)$").unwrap());
    let caps = RE.captures(trimmed)?;
    Some((caps[1].to_lowercase(), js_trim(&caps[2]).to_owned()))
}

fn host_glob_regex(pattern: &str) -> Option<Regex> {
    let mut source = String::from("^");
    for c in pattern.chars() {
        match c {
            '*' => source.push_str(".*"),
            '?' => source.push('.'),
            c if ".+^${}()|[]\\".contains(c) => {
                source.push('\\');
                source.push(c);
            }
            c => source.push(c),
        }
    }
    source.push('$');
    Regex::new(&source).ok()
}

/// Concrete `Host` aliases (no wildcards, not negated) in config order.
pub fn parse_ssh_config_aliases(content: &str) -> Vec<String> {
    let mut aliases: Vec<String> = Vec::new();
    for line in content.split('\n') {
        let Some((key, raw_value)) = parse_ssh_config_directive(line) else { continue };
        if key != "host" {
            continue;
        }
        let patterns = split_open_ssh_arguments(&raw_value);
        let negated: Vec<Regex> = patterns.iter().filter_map(|p| p.strip_prefix('!')).filter_map(host_glob_regex).collect();
        for pattern in &patterns {
            if pattern.starts_with('!') || pattern.contains('*') || pattern.contains('?') || negated.iter().any(|n| n.is_match(pattern)) {
                continue;
            }
            if !aliases.contains(pattern) {
                aliases.push(pattern.clone());
            }
        }
    }
    aliases
}

const MAX_INCLUDE_GLOB_MATCHES: usize = 256;
const MAX_INCLUDE_FILE_BYTES: u64 = 1024 * 1024;

fn expand_env(input: &str) -> Option<String> {
    let re = Regex::new(r"\$\{([^}]+)\}").unwrap();
    let mut missing = false;
    let out = re.replace_all(input, |caps: &regex::Captures| match std::env::var(&caps[1]) {
        Ok(v) => v,
        Err(_) => {
            missing = true;
            String::new()
        }
    });
    (!missing).then(|| out.into_owned())
}

fn expand_include_tokens(input: &str) -> Option<String> {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '%' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let Some(&token) = chars.get(i + 1) else {
            out.push('%');
            i += 1;
            continue;
        };
        match token {
            '%' => out.push('%'),
            'h' | 'n' | 'p' | 'r' | 'j' | 'k' | 'C' => return None,
            'd' => out.push_str(&home_dir()),
            'u' => out.push_str(&passwd_user().map(|(u, _)| u).or_else(|| std::env::var("USER").ok()).unwrap_or_default()),
            'i' => out.push_str(&user_id()),
            'l' => out.push_str(&local_hostname()),
            'L' => {
                let host = local_hostname();
                let short = host.split('.').next().filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or(host.clone());
                out.push_str(&short);
            }
            other => {
                out.push('%');
                out.push(other);
            }
        }
        i += 2;
    }
    Some(out)
}

fn glob_component_regex(component: &str) -> Option<Regex> {
    let mut source = String::from("^");
    let chars: Vec<char> = component.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => source.push_str("[^/]*"),
            '?' => source.push_str("[^/]"),
            '[' => {
                let close = chars[i + 1..].iter().position(|c| *c == ']').map(|p| p + i + 1);
                match close {
                    Some(end) => {
                        let mut class: String = chars[i + 1..end].iter().collect();
                        if let Some(rest) = class.strip_prefix('!') {
                            class = format!("^{rest}");
                        }
                        source.push('[');
                        source.push_str(&class.replace('\\', "\\\\"));
                        source.push(']');
                        i = end;
                    }
                    None => source.push_str("\\["),
                }
            }
            c if ".+^${}()|]\\".contains(c) => {
                source.push('\\');
                source.push(c);
            }
            c => source.push(c),
        }
        i += 1;
    }
    source.push('$');
    Regex::new(&source).ok()
}

fn glob_paths(pattern: &str) -> Vec<String> {
    let mut current: Vec<PathBuf> = vec![PathBuf::from("/")];
    for component in pattern.split('/').filter(|c| !c.is_empty()) {
        let mut next = Vec::new();
        if component.contains(['*', '?', '[']) {
            let Some(re) = glob_component_regex(component) else { return vec![] };
            for dir in &current {
                let Ok(entries) = std::fs::read_dir(dir) else { continue };
                let mut names: Vec<String> = entries.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
                names.sort();
                for name in names {
                    if name.starts_with('.') && !component.starts_with('.') {
                        continue;
                    }
                    if re.is_match(&name) {
                        next.push(dir.join(name));
                    }
                }
            }
        } else {
            for dir in &current {
                let candidate = dir.join(component);
                if candidate.symlink_metadata().is_ok() {
                    next.push(candidate);
                }
            }
        }
        current = next;
    }
    let mut out: Vec<String> = current.into_iter().map(|p| p.to_string_lossy().into_owned()).collect();
    out.sort();
    out
}

fn resolve_include_paths(pattern: &str, root_dir: &str) -> Vec<String> {
    let Some(with_env) = expand_env(pattern) else { return vec![] };
    let Some(with_tokens) = expand_include_tokens(&with_env) else { return vec![] };
    let absolute = if with_tokens == "~" {
        home_dir()
    } else if let Some(rest) = with_tokens.strip_prefix("~/").or_else(|| with_tokens.strip_prefix("~\\")) {
        crate::js::posix_join(&[&home_dir(), rest])
    } else if with_tokens.starts_with('/') {
        crate::js::posix_normalize(&with_tokens)
    } else {
        crate::js::posix_normalize(&crate::js::posix_join(&[root_dir, &with_tokens]))
    };
    if absolute.contains(['*', '?', '[']) {
        let mut matches = glob_paths(&absolute);
        matches.truncate(MAX_INCLUDE_GLOB_MATCHES);
        return matches;
    }
    if Path::new(&absolute).exists() { vec![absolute] } else { vec![] }
}

fn expand_config_file(path: &str, root_dir: &str, stack: &mut Vec<PathBuf>, out: &mut Vec<String>) {
    let Ok(canonical) = std::fs::canonicalize(path) else { return };
    if stack.contains(&canonical) {
        return;
    }
    let Ok(meta) = std::fs::metadata(&canonical) else { return };
    if !meta.is_file() || meta.len() > MAX_INCLUDE_FILE_BYTES {
        return;
    }
    let Ok(content) = std::fs::read_to_string(&canonical) else { return };
    stack.push(canonical);
    for line in content.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        match parse_ssh_config_directive(line) {
            Some((key, raw)) if key == "include" => {
                for arg in split_open_ssh_arguments(&raw) {
                    for matched in resolve_include_paths(&arg, root_dir) {
                        expand_config_file(&matched, root_dir, stack, out);
                    }
                }
            }
            _ => out.push(line.to_owned()),
        }
    }
    stack.pop();
}

/// Concrete Host aliases of the user's `~/.ssh/config`, Includes expanded.
pub fn load_user_ssh_config_aliases() -> Vec<String> {
    let config_path = Path::new(&home_dir()).join(".ssh").join("config");
    if !config_path.exists() {
        return vec![];
    }
    let root_dir = config_path.parent().unwrap().to_string_lossy().into_owned();
    let mut lines = Vec::new();
    expand_config_file(&config_path.to_string_lossy(), &root_dir, &mut Vec::new(), &mut lines);
    parse_ssh_config_aliases(&lines.join("\n"))
}

/// `resolveUserSshConfigHost` narrowed to the route the import needs.
pub async fn resolve_user_ssh_config_host(alias: &str) -> Option<SshAliasRoute> {
    let normalized = normalize_ssh_config_alias(Some(alias));
    let aliases = tokio::task::spawn_blocking(load_user_ssh_config_aliases).await.ok()?;
    if normalized.is_empty() || !aliases.iter().any(|a| normalize_ssh_config_alias(Some(a)) == normalized) {
        return None;
    }
    let resolved = resolve_with_ssh_g(alias).await?;
    if resolved.hostname.is_empty() {
        return None;
    }
    Some(SshAliasRoute { hostname: resolved.hostname, port: u64::from(resolved.port), username: resolved.user.unwrap_or_default() })
}
