//! Keyboard shortcuts: the UI's defaults plus the rules in `keybindings.json`, a JSON array of `{
//! key, command, when? }` the user may also edit by hand. A saved rule for a command replaces every
//! default of that command, entries this build cannot read are reported as issues and written back
//! unchanged, and the wire form is compiled (`{ command, shortcut, whenAst? }`). The defaults are
//! not copied into the file: the UI has them, so with the overrides-only form only the file's rules
//! travel.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use serde_json::{Map, Value, json};
use tokio::sync::{Mutex, broadcast};

use crate::defaults::DEFAULTS;
use crate::paths::write_atomically;

const MAX_VALUE_LENGTH: usize = 64;
const MAX_WHEN_LENGTH: usize = 256;
const MAX_WHEN_DEPTH: usize = 64;
const MAX_SCRIPT_ID_LENGTH: usize = 24;

/// The compiled shortcuts and the problems found reading the file.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    /// The file's valid rules, compiled, in file order.
    pub custom: Vec<Value>,
    pub issues: Vec<Value>,
}

impl Resolved {
    /// The wire form: only the file's rules when the client merges the defaults itself (it asked
    /// for overrides and compiled the same defaults), else defaults and rules merged here.
    pub fn wire(&self, overrides_only: bool) -> Value {
        if overrides_only {
            json!({ "keybindings": tail(self.custom.clone()), "issues": self.issues, "overridesOnly": true })
        } else {
            json!({ "keybindings": merge_with_defaults(&self.custom), "issues": self.issues })
        }
    }
}

pub struct Keybindings {
    path: PathBuf,
    /// Serializes read-modify-write of the file.
    lock: Mutex<()>,
    pub changes: broadcast::Sender<Resolved>,
}

impl Keybindings {
    pub fn new(path: PathBuf) -> Self {
        Self { path, lock: Mutex::new(()), changes: broadcast::channel(16).0 }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Resolved {
        load(&self.path)
    }

    /// Saves `rule`, in place of `replace` when given. The first rule saved for a command keeps
    /// the command's other defaults by copying them into the file, since a saved rule hides them.
    pub async fn upsert(&self, input: &Value) -> Result<Resolved, Value> {
        let _guard = self.lock.lock().await;
        let entries = self.writable()?;
        let rule = rule_from_input(input);
        let replace = input.get("replace").filter(|v| v.is_object()).map(rule_from_input);
        let same = |a: &Value, b: &Value| identity(a) == identity(b);
        let command = &rule["command"];
        let mut inherited = Vec::new();
        if !entries.iter().any(|(_, valid)| valid.as_ref().is_some_and(|r| &r["command"] == command)) && compile(&rule).is_some() {
            // With no saved rule for the command, every default of it is visible.
            inherited = DEFAULTS.keybindings.defaults
                .iter()
                .filter(|d| &d["command"] == command && !replace.as_ref().is_some_and(|r| same(d, r)) && !same(d, &rule))
                .cloned()
                .collect();
        }
        let retained: Vec<Value> = entries
            .into_iter()
            .filter(|(_, valid)| valid.as_ref().is_none_or(|r| !replace.as_ref().is_some_and(|t| same(r, t)) && !same(r, &rule)))
            .map(|(value, _)| value)
            .collect();
        let slots = DEFAULTS.keybindings.max_count - 1;
        if !inherited.is_empty() && retained.len() + inherited.len() > slots {
            return Err(config_error(&self.path, "Not enough room to save this shortcut and its inherited shortcuts.", None));
        }
        let skip = retained.len().saturating_sub(slots);
        let mut next = inherited;
        next.extend(retained.into_iter().skip(skip));
        next.push(rule);
        self.save(next)
    }

    /// Removes the saved rule equal to the input; the command's defaults come back when it was
    /// the last one.
    pub async fn remove(&self, input: &Value) -> Result<Resolved, Value> {
        let _guard = self.lock.lock().await;
        let target = rule_from_input(input);
        let next = self
            .writable()?
            .into_iter()
            .filter(|(_, valid)| valid.as_ref().is_none_or(|r| identity(r) != identity(&target)))
            .map(|(value, _)| value)
            .collect();
        self.save(next)
    }

    /// The file's entries, each with its rule when this build can read it. A file that is not a
    /// JSON array is not overwritten: the user has to repair it first.
    fn writable(&self) -> Result<Vec<(Value, Option<Value>)>, Value> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(config_error(&self.path, "failed to read keybindings config", Some(error.to_string()))),
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(Value::Array(entries)) => Ok(entries
                .into_iter()
                .map(|entry| {
                    let valid = decode_rule(&entry).ok().filter(|rule| compile(rule).is_some());
                    (entry, valid)
                })
                .collect()),
            Ok(_) => Err(config_error(&self.path, "expected JSON array", None)),
            Err(error) => Err(config_error(&self.path, "expected JSON array", Some(error.to_string()))),
        }
    }

    fn save(&self, entries: Vec<Value>) -> Result<Resolved, Value> {
        let text = format!("{}\n", serde_json::to_string_pretty(&Value::Array(entries)).unwrap_or_default());
        write_atomically(&self.path, text.as_bytes())
            .map_err(|error| config_error(&self.path, "failed to write keybindings config", Some(error.to_string())))?;
        let resolved = load(&self.path);
        let _ = self.changes.send(resolved.clone());
        Ok(resolved)
    }
}

fn load(path: &Path) -> Resolved {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Resolved { custom: Vec::new(), issues: Vec::new() },
        Err(error) => return malformed(format!("failed to read keybindings config ({error})")),
    };
    let entries = match serde_json::from_str::<Value>(&text) {
        Ok(Value::Array(entries)) => entries,
        Ok(_) => return malformed("expected JSON array".into()),
        Err(error) => return malformed(format!("expected JSON array ({error})")),
    };
    let mut resolved = Resolved { custom: Vec::new(), issues: Vec::new() };
    for (index, entry) in entries.iter().enumerate() {
        match decode_rule(entry).and_then(|rule| compile(&rule).ok_or_else(|| "Invalid keybinding rule".to_owned())) {
            Ok(compiled) => resolved.custom.push(compiled),
            Err(detail) => {
                eprintln!("[server] ignoring keybinding entry {index} in {}: {detail}", path.display());
                resolved.issues.push(json!({ "kind": "keybindings.invalid-entry", "index": index, "message": detail }));
            }
        }
    }
    resolved
}

fn malformed(message: String) -> Resolved {
    Resolved { custom: Vec::new(), issues: vec![json!({ "kind": "keybindings.malformed-config", "message": message })] }
}

fn config_error(path: &Path, detail: &str, cause: Option<String>) -> Value {
    let mut error = json!({ "_tag": "KeybindingsConfigParseError", "configPath": path.to_string_lossy(), "detail": detail });
    if let Some(cause) = cause {
        error["cause"] = Value::String(cause);
    }
    error
}

/// The `{ key, command, when? }` part of an upsert or remove payload.
fn rule_from_input(input: &Value) -> Value {
    let mut rule = json!({ "key": input["key"], "command": input["command"] });
    if let Some(when) = input.get("when").filter(|w| w.is_string()) {
        rule["when"] = when.clone();
    }
    rule
}

/// Checks one file entry the way the UI's `KeybindingRule` schema does; `key` and `when` are
/// trimmed.
fn decode_rule(entry: &Value) -> Result<Value, String> {
    let Value::Object(fields) = entry else { return Err("Expected an object".into()) };
    let text = |name: &str, max: usize, required: bool| -> Result<Option<String>, String> {
        match fields.get(name) {
            None if !required => Ok(None),
            Some(Value::String(value)) => {
                let value = value.trim();
                if value.is_empty() || value.chars().count() > max {
                    Err(format!("`{name}` must be 1 to {max} characters"))
                } else {
                    Ok(Some(value.to_owned()))
                }
            }
            _ => Err(format!("`{name}` must be a string")),
        }
    };
    let key = text("key", MAX_VALUE_LENGTH, true)?.unwrap_or_default();
    let when = text("when", MAX_WHEN_LENGTH, false)?;
    let command = fields.get("command").and_then(Value::as_str).unwrap_or_default();
    if !is_command(command) {
        return Err(format!("Unknown command `{command}`"));
    }
    let mut rule = json!({ "key": key, "command": command });
    if let Some(when) = when {
        rule["when"] = Value::String(when);
    }
    Ok(rule)
}

fn is_command(command: &str) -> bool {
    if DEFAULTS.keybindings.commands.iter().any(|c| c == command) {
        return true;
    }
    command
        .strip_prefix("script.")
        .and_then(|rest| rest.strip_suffix(".run"))
        .is_some_and(|id| {
            id.len() <= MAX_SCRIPT_ID_LENGTH
                && id.bytes().next().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// `{ command, shortcut, whenAst? }`, or None when the key or the condition does not parse.
pub fn compile(rule: &Value) -> Option<Value> {
    let shortcut = parse_shortcut(rule["key"].as_str()?)?;
    let mut compiled = json!({ "command": rule["command"], "shortcut": shortcut });
    if let Some(when) = rule.get("when").and_then(Value::as_str) {
        compiled["whenAst"] = parse_when(when)?;
    }
    Some(compiled)
}

/// Rules that mean the same: a hand-edited file may spell them differently (`cmd+k` and
/// `meta+k`, `a&&b` and `a && b`), so they are compared parsed.
fn identity(rule: &Value) -> Value {
    let key = rule["key"].as_str().and_then(parse_shortcut).unwrap_or_else(|| rule["key"].clone());
    let when = match rule.get("when").and_then(Value::as_str) {
        None => Value::Null,
        Some(text) => parse_when(text).unwrap_or_else(|| Value::String(text.to_owned())),
    };
    json!([rule["command"], key, when])
}

/// `mod+shift+k` into the UI's shortcut object; `space` is " ", `esc` is "escape", and a
/// trailing `++` is the plus key.
pub fn parse_shortcut(value: &str) -> Option<Value> {
    let lower = value.to_lowercase();
    let mut tokens: Vec<&str> = lower.split('+').map(str::trim).collect();
    let mut trailing_empty = 0;
    while tokens.last() == Some(&"") {
        trailing_empty += 1;
        tokens.pop();
    }
    match trailing_empty {
        0 => {}
        2 => tokens.push("+"),
        _ => return None,
    }
    if tokens.is_empty() || tokens.iter().any(|t| t.is_empty()) {
        return None;
    }
    let (mut meta, mut ctrl, mut shift, mut alt, mut modifier) = (false, false, false, false, false);
    let mut key: Option<&str> = None;
    for token in tokens {
        match token {
            "cmd" | "meta" => meta = true,
            "ctrl" | "control" => ctrl = true,
            "shift" => shift = true,
            "alt" | "option" => alt = true,
            "mod" => modifier = true,
            _ => {
                if key.is_some() || token.chars().any(char::is_whitespace) {
                    return None;
                }
                key = Some(match token {
                    "space" => " ",
                    "esc" => "escape",
                    other => other,
                });
            }
        }
    }
    Some(json!({ "key": key?, "metaKey": meta, "ctrlKey": ctrl, "shiftKey": shift, "altKey": alt, "modKey": modifier }))
}

#[derive(Clone, PartialEq)]
enum Token {
    And,
    Or,
    Not,
    Open,
    Close,
    Name(String),
}

fn tokenize(expression: &str) -> Option<Vec<Token>> {
    let chars: Vec<char> = expression.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            _ if c.is_whitespace() => i += 1,
            '&' if next == Some('&') => (tokens.push(Token::And), i += 2).1,
            '|' if next == Some('|') => (tokens.push(Token::Or), i += 2).1,
            '!' => (tokens.push(Token::Not), i += 1).1,
            '(' => (tokens.push(Token::Open), i += 1).1,
            ')' => (tokens.push(Token::Close), i += 1).1,
            _ if c.is_ascii_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_alphanumeric() || matches!(chars[i], '_' | '.' | '-')) {
                    i += 1;
                }
                tokens.push(Token::Name(chars[start..i].iter().collect()));
            }
            _ => return None,
        }
    }
    Some(tokens)
}

/// A `when` condition (`a && !(b || c)`) into the UI's AST: `!` binds tightest, then `&&`, then
/// `||`, all left-associative.
pub fn parse_when(expression: &str) -> Option<Value> {
    struct Parser {
        tokens: Vec<Token>,
        at: usize,
    }
    impl Parser {
        fn peek(&self) -> Option<&Token> {
            self.tokens.get(self.at)
        }
        fn primary(&mut self, depth: usize) -> Option<Value> {
            if depth > MAX_WHEN_DEPTH {
                return None;
            }
            match self.peek()?.clone() {
                Token::Name(name) => {
                    self.at += 1;
                    Some(json!({ "type": "identifier", "name": name }))
                }
                Token::Open => {
                    self.at += 1;
                    let node = self.or(depth + 1)?;
                    (self.peek() == Some(&Token::Close)).then(|| self.at += 1)?;
                    Some(node)
                }
                _ => None,
            }
        }
        fn unary(&mut self, depth: usize) -> Option<Value> {
            let mut nots = 0;
            while self.peek() == Some(&Token::Not) {
                self.at += 1;
                nots += 1;
                if nots > MAX_WHEN_DEPTH {
                    return None;
                }
            }
            let mut node = self.primary(depth)?;
            for _ in 0..nots {
                node = json!({ "type": "not", "node": node });
            }
            Some(node)
        }
        fn and(&mut self, depth: usize) -> Option<Value> {
            let mut left = self.unary(depth)?;
            while self.peek() == Some(&Token::And) {
                self.at += 1;
                left = json!({ "type": "and", "left": left, "right": self.unary(depth)? });
            }
            Some(left)
        }
        fn or(&mut self, depth: usize) -> Option<Value> {
            let mut left = self.and(depth)?;
            while self.peek() == Some(&Token::Or) {
                self.at += 1;
                left = json!({ "type": "or", "left": left, "right": self.and(depth)? });
            }
            Some(left)
        }
    }
    let tokens = tokenize(expression)?;
    if tokens.is_empty() {
        return None;
    }
    let mut parser = Parser { tokens, at: 0 };
    let ast = parser.or(0)?;
    (parser.at == parser.tokens.len()).then_some(ast)
}

/// The defaults of commands without a saved rule, then the saved rules; the last 256 count.
pub fn merge_with_defaults(custom: &[Value]) -> Vec<Value> {
    static RESOLVED: LazyLock<&'static [Value]> = LazyLock::new(|| &DEFAULTS.keybindings.resolved);
    let mut merged: Vec<Value> = RESOLVED
        .iter()
        .filter(|d| !custom.iter().any(|c| c["command"] == d["command"]))
        .cloned()
        .collect();
    merged.extend(custom.iter().cloned());
    tail(merged)
}

fn tail(mut rules: Vec<Value>) -> Vec<Value> {
    let max = DEFAULTS.keybindings.max_count;
    if rules.len() > max {
        rules.drain(..rules.len() - max);
    }
    rules
}

/// Whether the client compiled the same default shortcuts.
pub fn digest_matches(payload: &Map<String, Value>) -> bool {
    payload.get("keybindingsDefaultsDigest").and_then(Value::as_str) == Some(DEFAULTS.keybindings.digest.as_str())
}

/// Whether a subscriber's request lets it receive only the file's rules.
pub fn overrides_only(payload: &Map<String, Value>) -> bool {
    payload.get("omitKeybindings") != Some(&Value::Bool(true))
        && payload.get("keybindingsOverridesOnly") == Some(&Value::Bool(true))
        && digest_matches(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_the_defaults_as_the_ui_does() {
        let compiled: Vec<Value> = DEFAULTS.keybindings.defaults.iter().filter_map(compile).collect();
        assert_eq!(compiled, DEFAULTS.keybindings.resolved);
    }

    #[test]
    fn parses_shortcuts_and_conditions() {
        assert_eq!(parse_shortcut("Mod+Shift+K").unwrap()["key"], "k");
        assert_eq!(parse_shortcut("ctrl++").unwrap()["key"], "+");
        assert_eq!(parse_shortcut("space").unwrap()["key"], " ");
        assert!(parse_shortcut("mod+").is_none());
        assert!(parse_shortcut("a+b").is_none());
        assert_eq!(
            parse_when("a && !(b || c)").unwrap(),
            json!({ "type": "and", "left": { "type": "identifier", "name": "a" }, "right": { "type": "not", "node": {
                "type": "or", "left": { "type": "identifier", "name": "b" }, "right": { "type": "identifier", "name": "c" } } } })
        );
        assert!(parse_when("a &&").is_none());
        assert!(parse_when("(a").is_none());
        assert!(parse_when("a b").is_none());
        assert!(parse_when("").is_none());
    }

    #[test]
    fn reports_bad_entries_and_keeps_them_on_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keybindings.json");
        std::fs::write(&path, r#"[{"key":"mod+j","command":"nope"},{"key":"mod+k","command":"sidebar.toggle"}]"#).unwrap();
        let bindings = Keybindings::new(path.clone());
        let loaded = bindings.load();
        assert_eq!(loaded.custom.len(), 1);
        assert_eq!(loaded.issues[0]["kind"], "keybindings.invalid-entry");
        assert_eq!(loaded.issues[0]["index"], 0);
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        // `cmd+k` is not `mod+k`: nothing is removed. The unreadable entry stays either way.
        let kept = runtime.block_on(bindings.remove(&json!({ "key": "cmd+k", "command": "sidebar.toggle" }))).unwrap();
        assert_eq!(kept.custom.len(), 1);
        let removed = runtime.block_on(bindings.remove(&json!({ "key": "mod+k", "command": "sidebar.toggle" }))).unwrap();
        assert!(removed.custom.is_empty());
        let file: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(file, json!([{ "key": "mod+j", "command": "nope" }]));
    }

    #[test]
    fn a_first_rule_keeps_the_commands_other_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let bindings = Keybindings::new(dir.path().join("keybindings.json"));
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let command = "workspace.focusNext";
        let defaults: Vec<&Value> = DEFAULTS.keybindings.defaults.iter().filter(|d| d["command"] == command).collect();
        assert!(defaults.len() > 1, "pick a command with several defaults");
        let replaced = defaults[0].clone();
        let input = json!({ "key": "mod+alt+n", "command": command, "replace": replaced });
        let resolved = runtime.block_on(bindings.upsert(&input)).unwrap();
        // The replaced default is gone, the others are kept, the new rule is last.
        assert_eq!(resolved.custom.len(), defaults.len());
        assert_eq!(resolved.custom.last().unwrap()["shortcut"]["key"], "n");
        let merged = merge_with_defaults(&resolved.custom);
        assert!(!merged.contains(&compile(&replaced).unwrap()));
        // Saving the same rule again does not repeat it.
        let again = runtime.block_on(bindings.upsert(&json!({ "key": "mod+alt+n", "command": command }))).unwrap();
        assert_eq!(again.custom.len(), defaults.len());
        // Overrides-only sends the file's rules; the full form is the same once merged.
        assert_eq!(again.wire(true)["keybindings"].as_array().unwrap().len(), defaults.len());
        assert_eq!(again.wire(false)["keybindings"], json!(merge_with_defaults(&again.custom)));
    }

    #[test]
    fn a_file_that_is_not_an_array_is_reported_and_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keybindings.json");
        std::fs::write(&path, "{ not-json").unwrap();
        let bindings = Keybindings::new(path.clone());
        assert_eq!(bindings.load().issues[0]["kind"], "keybindings.malformed-config");
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let error = runtime.block_on(bindings.upsert(&json!({ "key": "mod+j", "command": "sidebar.toggle" }))).unwrap_err();
        assert_eq!(error["_tag"], "KeybindingsConfigParseError");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not-json");
    }
}
