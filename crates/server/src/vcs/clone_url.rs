//! Clone URLs: which protocol one uses, the same repository over the other protocol, and the URL
//! without the login it may carry.

use std::sync::LazyLock;

use regex::{Captures, Regex};

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Protocol {
    Ssh,
    Https,
}

pub struct CloneUrl {
    pub protocol: Protocol,
    pub host: String,
    pub path: String,
    custom_port: bool,
    scp: bool,
}

impl CloneUrl {
    pub fn parse(url: &str) -> Option<CloneUrl> {
        // Userinfo may contain `@`; the last one before the first slash separates the host.
        static WITH_SCHEME: LazyLock<Regex> = LazyLock::new(|| regex(r"^(ssh|https?)://(?:[^/\s]*@)?(\[[^\]@/\s]+\]|[^@:/\s]+)(:\d+)?/(.+)$"));
        static SCP: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:[^@/\s]+@)?(\[[^\]@/\s]+\]|[^:/\s\[\]]+):(.+)$"));
        let url = url.trim();
        if let Some(found) = WITH_SCHEME.captures(url) {
            return Some(CloneUrl {
                protocol: if &found[1] == "ssh" { Protocol::Ssh } else { Protocol::Https },
                host: found[2].to_owned(),
                path: found[4].to_owned(),
                custom_port: found.get(3).is_some(),
                scp: false,
            });
        }
        let found = SCP.captures(url).filter(|found| !found[2].starts_with("//"))?;
        Some(CloneUrl { protocol: Protocol::Ssh, host: found[1].to_owned(), path: found[2].to_owned(), custom_port: false, scp: true })
    }

    /// `owner/name` (or a GitLab group path), without the slashes and `.git` around it.
    pub fn repository(&self) -> &str {
        let path = self.path.split(['?', '#']).next().unwrap_or_default().trim_matches('/');
        path.strip_suffix(".git").unwrap_or(path)
    }
}

/// The URL of the same repository over `protocol`, because a machine may only have SSH keys or
/// only an HTTPS credential helper. None when it cannot be told, such as with a custom port.
pub fn over(url: &str, protocol: Protocol) -> Option<String> {
    let parsed = CloneUrl::parse(url)?;
    if parsed.protocol == protocol {
        return Some(url.trim().to_owned());
    }
    if parsed.custom_port || (parsed.scp && parsed.path.starts_with('/')) || (parsed.protocol == Protocol::Https && url.contains(['?', '#'])) {
        return None;
    }
    let host = match (parsed.host.to_ascii_lowercase().as_str(), protocol) {
        ("bitbucket.org" | "ssh.bitbucket.org" | "altssh.bitbucket.org", Protocol::Ssh) => "ssh.bitbucket.org".to_owned(),
        ("bitbucket.org" | "ssh.bitbucket.org" | "altssh.bitbucket.org", Protocol::Https) => "bitbucket.org".to_owned(),
        // Azure puts the repository elsewhere in each of its two addresses.
        (azure, _) if azure.ends_with("dev.azure.com") || azure.ends_with(".visualstudio.com") => return None,
        _ => parsed.host,
    };
    Some(match protocol {
        Protocol::Ssh => format!("git@{host}:{}", parsed.path),
        Protocol::Https => format!("https://{host}/{}", parsed.path),
    })
}

/// The URL as clients may see it: no login, and no query, which could only be a token. git is
/// still given the whole one.
pub fn without_login(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_owned() };
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = authority.rsplit('@').next().unwrap_or(authority);
    if host == authority && !url.contains('?') {
        return url.to_owned();
    }
    let user = authority[..authority.len() - host.len()].split([':', '@']).next().filter(|user| scheme == "ssh" && !user.is_empty());
    let clean = |text: &str| text.split('?').next().unwrap_or_default().to_owned();
    format!("{scheme}://{}{}{}", user.map(|user| format!("{user}@")).unwrap_or_default(), clean(host), clean(path))
}

/// A line of git's output without the logins of URLs it repeats.
pub fn redact(text: &str) -> String {
    static QUOTED_QUERY: LazyLock<Regex> = LazyLock::new(|| regex(r#"(?i)(?:'([a-z][a-z0-9+.-]*://[^\s?]*)\?.*'|"([a-z][a-z0-9+.-]*://[^\s?]*)\?.*")"#));
    static QUERY: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)\b([a-z][a-z0-9+.-]*://[^\s?]*)\?\S*"));
    static LOGIN: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)\b([a-z][a-z0-9+.-]*://)[^\s/?#]+@"));
    let text = QUOTED_QUERY.replace_all(text, |found: &Captures| format!("'{}'", found.get(1).or(found.get(2)).map_or("", |m| m.as_str())));
    let text = QUERY.replace_all(&text, "$1");
    LOGIN.replace_all(&text, "$1").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_over_the_other_protocol() {
        assert_eq!(over("https://github.com/acme/web.git", Protocol::Ssh).as_deref(), Some("git@github.com:acme/web.git"));
        assert_eq!(over("git@github.com:acme/web.git", Protocol::Https).as_deref(), Some("https://github.com/acme/web.git"));
        assert_eq!(over("ssh://git@host:2222/acme/web", Protocol::Https), None);
        assert_eq!(over("/srv/repos/web", Protocol::Https), None);
        assert_eq!(over("https://dev.azure.com/org/_git/web", Protocol::Ssh), None);
    }

    #[test]
    fn logins_never_reach_the_client() {
        assert_eq!(without_login("https://me:se@cret@host.dev/a/b.git?token=x"), "https://host.dev/a/b.git");
        assert_eq!(without_login("ssh://git@host.dev/a/b.git"), "ssh://git@host.dev/a/b.git");
        assert_eq!(without_login("git@host.dev:a/b.git"), "git@host.dev:a/b.git");
        assert_eq!(redact("fatal: unable to access 'https://me:pw@host/a?token=it's': refused"), "fatal: unable to access 'https://host/a': refused");
        assert_eq!(redact("https://host/a?token=1 failed"), "https://host/a failed");
    }
}
