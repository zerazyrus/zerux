//! Flag values as the source CLI reads them: empty means absent, numeric ids, integers,
//! `--<flag>` / `--<flag>-file <path|->` text and `--fields-json`.

use std::path::Path;

use serde_json::{Map, Value};

use crate::format::js;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError {
    pub code: &'static str,
    pub message: String,
}

impl CliError {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self { code: "invalid_argument", message: message.into() }
    }

    pub fn runtime(message: impl Into<String>) -> Self {
        Self { code: "runtime_error", message: message.into() }
    }
}

pub type Res<T> = Result<T, CliError>;

/// What a command reads besides its flags.
pub struct Input<'a> {
    pub cwd: &'a Path,
    /// Today as YYYY-MM-DD in local time.
    pub today: &'a str,
    pub stdin: &'a mut dyn FnMut() -> Res<Vec<u8>>,
}

/// `getOptionalStringFlag`: an empty value counts as absent.
pub fn optional(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

/// `getRequiredStringFlag`.
pub fn required<'a>(value: &'a Option<String>, flag: &str) -> Res<&'a str> {
    optional(value).ok_or_else(|| CliError::invalid(format!("Missing required --{flag}")))
}

fn numeric_id(raw: &str, flag: &str) -> Res<String> {
    let id = raw.strip_prefix('#').unwrap_or(raw);
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(CliError::invalid(format!("--{flag} takes a numeric PMS id, got \"{id}\"")));
    }
    Ok(id.to_string())
}

/// `idFlag`: the positional id or `--id`.
pub fn id(value: Option<&str>) -> Res<String> {
    match value.filter(|v| !v.is_empty()) {
        Some(raw) => numeric_id(raw, "id"),
        None => Err(CliError::invalid("Missing required --id")),
    }
}

/// `optionalIdFlag`, e.g. `--project` or `--assignee`.
pub fn optional_id(value: &Option<String>, flag: &str) -> Res<Option<String>> {
    optional(value).map(|raw| numeric_id(raw, flag)).transpose()
}

/// `kindFlag`: ticket or task.
pub fn kind(value: &Option<String>, fallback: &'static str) -> Res<String> {
    let kind = optional(value).unwrap_or(fallback);
    if kind != "ticket" && kind != "task" {
        return Err(CliError::invalid("--kind must be ticket or task"));
    }
    Ok(kind.to_string())
}

fn number(value: &Option<String>, flag: &str) -> Res<Option<f64>> {
    let Some(raw) = optional(value) else { return Ok(None) };
    let invalid = || CliError::invalid(format!("Invalid numeric value for --{flag}"));
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(invalid());
    }
    let parsed: f64 = trimmed.parse().map_err(|_| invalid())?;
    if !parsed.is_finite() {
        return Err(invalid());
    }
    Ok(Some(parsed))
}

fn integer(value: &Option<String>, flag: &str, min: f64, what: &str) -> Res<Option<u64>> {
    match number(value, flag)? {
        None => Ok(None),
        Some(n) if n.fract() == 0.0 && n >= min => Ok(Some(n as u64)),
        Some(_) => Err(CliError::invalid(format!("Invalid {what} integer for --{flag}"))),
    }
}

/// `getOptionalNonNegativeIntegerFlag`.
pub fn non_negative(value: &Option<String>, flag: &str) -> Res<Option<u64>> {
    integer(value, flag, 0.0, "non-negative")
}

/// `getOptionalPositiveIntegerFlag`.
pub fn positive(value: &Option<String>, flag: &str) -> Res<Option<u64>> {
    integer(value, flag, 1.0, "positive")
}

/// `readTextOrFileFlag`: `--<flag> <text>` or `--<flag>-file <path|->`, refusing both and a blank file.
pub fn text_or_file(
    text: &Option<String>,
    file: &Option<String>,
    flag: &str,
    required_flag: bool,
    input: &mut Input,
) -> Res<Option<String>> {
    let file_flag = format!("{flag}-file");
    match (text, file) {
        (Some(_), Some(_)) => Err(CliError::invalid(format!("Use either --{flag} or --{file_flag}, not both"))),
        (None, None) if required_flag => Err(CliError::invalid(format!("Missing --{flag} or --{file_flag}"))),
        (None, None) => Ok(None),
        (Some(text), None) => Ok(Some(text.clone())),
        (None, Some(_)) => {
            let path = required(file, &file_flag)?;
            let text = read_body_file(path, input)?;
            if text.trim().is_empty() {
                let source = if path == "-" { "stdin" } else { path };
                return Err(CliError::invalid(format!("Missing --{flag}: {source} is empty")));
            }
            Ok(Some(text))
        }
    }
}

fn read_body_file(path: &str, input: &mut Input) -> Res<String> {
    if path == "-" {
        let bytes = (input.stdin)()?;
        return decode_input_text(&bytes, "stdin");
    }
    let resolved = input.cwd.join(path);
    let resolved = resolved.to_string_lossy();
    let bytes = std::fs::read(resolved.as_ref())
        .map_err(|error| CliError::invalid(format!("Could not read {resolved}: {}", error_code(&error))))?;
    decode_input_text(&bytes, &resolved)
}

/// Node's error code for the usual read failures.
fn error_code(error: &std::io::Error) -> String {
    match error.raw_os_error() {
        Some(2) => "ENOENT".into(),
        Some(13) => "EACCES".into(),
        Some(20) => "ENOTDIR".into(),
        Some(21) => "EISDIR".into(),
        Some(1) => "EPERM".into(),
        _ => error.to_string(),
    }
}

/// UTF-8, or UTF-16 with a BOM as Windows PowerShell 5.1 saves it; UTF-32 is refused.
pub fn decode_input_text(bytes: &[u8], source: &str) -> Res<String> {
    let utf32 = bytes.starts_with(&[0xff, 0xfe, 0, 0]) || bytes.starts_with(&[0, 0, 0xfe, 0xff]);
    if utf32 {
        return Err(CliError::invalid(format!("{source} is UTF-32 text. Save it as UTF-8 and try again.")));
    }
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest
            .chunks(2)
            .map(|pair| match (pair, le) {
                ([a, b], true) => u16::from_le_bytes([*a, *b]),
                ([a, b], false) => u16::from_be_bytes([*a, *b]),
                _ => 0xfffd,
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    Ok(match bytes {
        [0xff, 0xfe, rest @ ..] => utf16(rest, true),
        [0xfe, 0xff, rest @ ..] => utf16(rest, false),
        _ => String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)).into_owned(),
    })
}

/// `looksQuoteStripped`: `{a:b}` or `[a,b]` whose quotes a shell dropped.
fn looks_quote_stripped(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.contains('"') {
        return false;
    }
    let is_array = trimmed.starts_with('[') && trimmed.ends_with(']');
    let is_object = trimmed.starts_with('{') && trimmed.ends_with('}');
    if !is_array && !is_object || serde_json::from_str::<Value>(trimmed).is_ok() || trimmed.len() < 2 {
        return false;
    }
    let body = trimmed[1..trimmed.len() - 1].trim();
    if body.is_empty() {
        return false;
    }
    let token = |s: &str, colon: bool| {
        !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.+-".contains(c) || (colon && c == ':'))
    };
    body.split(',').map(str::trim).all(|entry| {
        if is_object {
            entry.split_once(':').is_some_and(|(k, v)| token(k, false) && token(v, false))
        } else {
            token(entry, true)
        }
    })
}

fn quote_stripped_message(flag: &str, raw: &str) -> String {
    let is_array = raw.trim().starts_with('[');
    let escaped = if is_array { r#"'[\"a\",\"b\"]'"# } else { r#"'{\"key\":\"value\"}'"# };
    let spaced = if is_array { r#""[\"a b\",\"c\"]""# } else { r#""{\"key\":\"a b\"}""# };
    format!(
        "--{flag} is not valid JSON: its quotes are missing.\n\
         If you ran this from Windows PowerShell 5.1, it strips inner quotes when building a native command line, even from a variable, so a correct value can still arrive damaged.\n\
         In Windows PowerShell 5.1, write each inner quote as \\\": --{flag} {escaped}\n\
         If the JSON contains spaces, put --% before the flag instead: --% --{flag} {spaced}\n\
         Or run the command from PowerShell 7.3+ or Git Bash, which keep the quotes."
    )
}

/// `fieldsFlag`: `--fields-json` as a string map (`{}` when absent).
pub fn fields_json(value: &Option<String>) -> Res<Map<String, Value>> {
    let Some(raw) = value else { return Ok(Map::new()) };
    if raw.is_empty() {
        return Err(CliError::invalid("Missing value for --fields-json"));
    }
    if looks_quote_stripped(raw) {
        return Err(CliError::invalid(quote_stripped_message("fields-json", raw)));
    }
    let parsed: Value =
        serde_json::from_str(raw).map_err(|_| CliError::invalid("--fields-json is not valid JSON"))?;
    let Value::Object(map) = parsed else {
        return Err(CliError::invalid("--fields-json must be a JSON object"));
    };
    Ok(map.into_iter().map(|(key, value)| (key, Value::String(js(Some(&value))))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(s: &str) -> Option<String> {
        Some(s.to_string())
    }

    #[test]
    fn reads_ids_and_numbers() {
        assert_eq!(id(Some("#1596498")).unwrap(), "1596498");
        assert_eq!(id(None).unwrap_err().message, "Missing required --id");
        assert_eq!(id(Some("TT-1")).unwrap_err().message, "--id takes a numeric PMS id, got \"TT-1\"");
        assert_eq!(optional_id(&some(""), "project").unwrap(), None);
        assert_eq!(
            optional_id(&some("x"), "assignee").unwrap_err().message,
            "--assignee takes a numeric PMS id, got \"x\""
        );
        assert_eq!(non_negative(&some(" 2 "), "hours").unwrap(), Some(2));
        assert_eq!(non_negative(&some("1.5"), "hours").unwrap_err().message, "Invalid non-negative integer for --hours");
        assert_eq!(non_negative(&some("-1"), "offset").unwrap_err().message, "Invalid non-negative integer for --offset");
        assert_eq!(non_negative(&some("abc"), "offset").unwrap_err().message, "Invalid numeric value for --offset");
        assert_eq!(positive(&some("0"), "page").unwrap_err().message, "Invalid positive integer for --page");
        assert_eq!(kind(&None, "task").unwrap(), "task");
        assert_eq!(kind(&some("project"), "ticket").unwrap_err().message, "--kind must be ticket or task");
    }

    #[test]
    fn reads_fields_json() {
        let map = fields_json(&some(r#"{"a":"x","n":3,"b":true,"z":null,"l":[1,2]}"#)).unwrap();
        assert_eq!(serde_json::to_string(&map).unwrap(), r#"{"a":"x","n":"3","b":"true","z":"null","l":"1,2"}"#);
        assert_eq!(fields_json(&some("[1]")).unwrap_err().message, "--fields-json must be a JSON object");
        assert_eq!(fields_json(&some("{x")).unwrap_err().message, "--fields-json is not valid JSON");
        assert!(fields_json(&some("{key:value}")).unwrap_err().message.starts_with("--fields-json is not valid JSON: its quotes are missing."));
        assert_eq!(fields_json(&some("")).unwrap_err().message, "Missing value for --fields-json");
    }

    #[test]
    fn reads_text_or_file() {
        let dir = std::env::temp_dir().join(format!("zerux-cli-flags-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("body.md"), "\u{feff}Xin chào").unwrap();
        std::fs::write(dir.join("blank.md"), " \n").unwrap();
        let mut stdin = || Ok(vec![0xff, 0xfe, b'h', 0, b'i', 0]);
        let mut input = Input { cwd: &dir, today: "2026-12-20", stdin: &mut stdin };
        let read = |text: Option<String>, file: Option<String>, required: bool, input: &mut Input| {
            text_or_file(&text, &file, "body", required, input)
        };
        assert_eq!(read(None, some("body.md"), true, &mut input).unwrap().unwrap(), "Xin chào");
        assert_eq!(read(None, some("-"), true, &mut input).unwrap().unwrap(), "hi");
        assert_eq!(read(some(""), None, true, &mut input).unwrap().unwrap(), "");
        assert_eq!(read(None, None, false, &mut input).unwrap(), None);
        assert_eq!(read(None, None, true, &mut input).unwrap_err().message, "Missing --body or --body-file");
        assert_eq!(
            read(some("a"), some("b"), false, &mut input).unwrap_err().message,
            "Use either --body or --body-file, not both"
        );
        assert_eq!(read(None, some("blank.md"), true, &mut input).unwrap_err().message, "Missing --body: blank.md is empty");
        let missing = read(None, some("nope.md"), true, &mut input).unwrap_err().message;
        assert_eq!(missing, format!("Could not read {}: ENOENT", dir.join("nope.md").display()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
