//! `sftp-ignore.ts`: gitignore-style matching on paths relative to the SFTP root.

use regex::Regex;

struct IgnoreRule {
    regex: Regex,
    negate: bool,
    directory_only: bool,
}

fn escape_char(c: char, out: &mut String) {
    if ".+^${}()|[]\\".contains(c) {
        out.push('\\');
    }
    out.push(c);
}

/// Escapes everything except glob syntax, which becomes the gitignore equivalent.
fn glob_to_regex_source(glob: &str) -> String {
    let chars: Vec<char> = glob.chars().collect();
    let mut source = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '*' && chars.get(i + 1) == Some(&'*') {
            if chars.get(i + 2) == Some(&'/') {
                source.push_str("(?:.*/)?");
                i += 2;
            } else {
                source.push_str(".*");
                i += 1;
            }
        } else if c == '*' {
            source.push_str("[^/]*");
        } else if c == '?' {
            source.push_str("[^/]");
        } else {
            escape_char(c, &mut source);
        }
        i += 1;
    }
    source
}

fn compile_rule(pattern: &str) -> Option<IgnoreRule> {
    let mut body = js_trim(pattern);
    if body.is_empty() || body.starts_with('#') {
        return None;
    }
    let negate = body.starts_with('!');
    if negate {
        body = &body[1..];
    }
    let directory_only = body.ends_with('/');
    let body = body.trim_end_matches('/');
    let anchored = body.contains('/');
    let body = body.trim_start_matches('/');
    if body.is_empty() {
        return None;
    }
    let prefix = if anchored { "^" } else { "^(?:.*/)?" };
    let regex = Regex::new(&format!("{prefix}{}$", glob_to_regex_source(body))).ok()?;
    Some(IgnoreRule { regex, negate, directory_only })
}

/// JS `String.prototype.trim` (whitespace + line terminators + BOM).
pub fn js_trim(value: &str) -> &str {
    value.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

/// Paths relative to the SFTP root; an ignored folder ignores everything under it.
pub struct IgnoreMatcher {
    rules: Vec<IgnoreRule>,
}

impl IgnoreMatcher {
    pub fn new<S: AsRef<str>>(patterns: &[S]) -> Self {
        IgnoreMatcher { rules: patterns.iter().filter_map(|p| compile_rule(p.as_ref())).collect() }
    }

    fn matches(&self, path: &str, is_directory: bool) -> bool {
        let mut ignored = false;
        for rule in &self.rules {
            if (!rule.directory_only || is_directory) && rule.regex.is_match(path) {
                ignored = !rule.negate;
            }
        }
        ignored
    }

    pub fn is_ignored(&self, relative_path: &str, is_directory: bool) -> bool {
        let segments: Vec<&str> = relative_path.split('/').filter(|s| !s.is_empty()).collect();
        for i in 1..segments.len() {
            if self.matches(&segments[..i].join("/"), true) {
                return true;
            }
        }
        !segments.is_empty() && self.matches(&segments.join("/"), is_directory)
    }
}
