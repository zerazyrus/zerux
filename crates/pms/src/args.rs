//! Input validation the TS does with zod schemas. Messages name the offending path; custom zod
//! messages (refinements) are kept verbatim.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::js;

pub type Res<T> = Result<T, String>;

static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d+$").unwrap());
static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").unwrap());

fn describe(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

pub fn invalid(path: &str, message: impl AsRef<str>) -> String {
    if path.is_empty() {
        format!("Invalid input: {}", message.as_ref())
    } else {
        format!("Invalid input at \"{path}\": {}", message.as_ref())
    }
}

fn expected(path: &str, what: &str, value: Option<&Value>) -> String {
    invalid(path, format!("expected {what}, received {}", describe(value)))
}

/// The argument object of an action.
pub fn object<'a>(input: Option<&'a Value>) -> Res<&'a Map<String, Value>> {
    match input {
        Some(Value::Object(map)) => Ok(map),
        other => Err(expected("", "object", other)),
    }
}

pub fn string(value: Option<&Value>, path: &str, min: usize, max: usize) -> Res<String> {
    let Some(Value::String(s)) = value else {
        return Err(expected(path, "string", value));
    };
    let len = js::js_len(s);
    if len < min {
        return Err(invalid(path, format!("too small: expected string to have >={min} characters")));
    }
    if len > max {
        return Err(invalid(path, format!("too big: expected string to have <={max} characters")));
    }
    Ok(s.clone())
}

/// `z.string().trim().min().max()`: the trimmed value.
pub fn trimmed(value: Option<&Value>, path: &str, min: usize, max: usize) -> Res<String> {
    let Some(Value::String(s)) = value else {
        return Err(expected(path, "string", value));
    };
    string(Some(&Value::String(js::trim(s).to_string())), path, min, max)
}

pub fn nullable_string(value: Option<&Value>, path: &str, min: usize, max: usize) -> Res<Option<String>> {
    match value {
        Some(Value::Null) => Ok(None),
        other => string(other, path, min, max).map(Some),
    }
}

/// An optional field: absent is `None`, `null` is rejected like zod's `.optional()`.
pub fn optional<T>(
    value: Option<&Value>,
    read: impl FnOnce(Option<&Value>) -> Res<T>,
) -> Res<Option<T>> {
    match value {
        None => Ok(None),
        some => read(some).map(Some),
    }
}

pub fn id(value: Option<&Value>, path: &str) -> Res<String> {
    let Some(Value::String(s)) = value else {
        return Err(expected(path, "string", value));
    };
    if !ID.is_match(s) {
        return Err(invalid(path, "Invalid string: must match pattern /^\\d+$/"));
    }
    Ok(s.clone())
}

pub fn date(value: Option<&Value>, path: &str) -> Res<String> {
    let Some(Value::String(s)) = value else {
        return Err(expected(path, "string", value));
    };
    if !DATE.is_match(s) {
        return Err(invalid(path, "Invalid string: must match pattern /^\\d{4}-\\d{2}-\\d{2}$/"));
    }
    Ok(s.clone())
}

pub fn one_of(value: Option<&Value>, path: &str, options: &[&str]) -> Res<String> {
    match value {
        Some(Value::String(s)) if options.contains(&s.as_str()) => Ok(s.clone()),
        _ => Err(invalid(
            path,
            format!(
                "Invalid option: expected one of {}",
                options.iter().map(|o| format!("\"{o}\"")).collect::<Vec<_>>().join("|")
            ),
        )),
    }
}

/// An id, or the literal `all`.
pub fn id_or_all(value: Option<&Value>, path: &str) -> Res<String> {
    match value {
        Some(Value::String(s)) if s == "all" => Ok(s.clone()),
        other => id(other, path),
    }
}

/// An id or an empty string.
pub fn id_or_empty(value: Option<&Value>, path: &str) -> Res<String> {
    match value {
        Some(Value::String(s)) if s.is_empty() => Ok(String::new()),
        other => id(other, path),
    }
}

/// `z.number().int()` (safe integers only), at least `min`.
pub fn int(value: Option<&Value>, path: &str, min: i64) -> Res<i64> {
    let Some(Value::Number(n)) = value else {
        return Err(expected(path, "number", value));
    };
    let f = n.as_f64().unwrap_or(f64::NAN);
    if f.fract() != 0.0 || f.abs() > 9_007_199_254_740_991.0 {
        return Err(expected(path, "int", value));
    }
    let i = f as i64;
    if i < min {
        return Err(invalid(path, format!("too small: expected number to be >={min}")));
    }
    Ok(i)
}

pub fn number(value: Option<&Value>, path: &str) -> Res<f64> {
    match value {
        Some(Value::Number(n)) => Ok(n.as_f64().unwrap_or(f64::NAN)),
        other => Err(expected(path, "number", other)),
    }
}

pub fn boolean(value: Option<&Value>, path: &str) -> Res<bool> {
    match value {
        Some(Value::Bool(b)) => Ok(*b),
        other => Err(expected(path, "boolean", other)),
    }
}

/// `z.array(item).max(max)`.
pub fn list<T>(
    value: Option<&Value>,
    path: &str,
    max: usize,
    mut item: impl FnMut(Option<&Value>, &str) -> Res<T>,
) -> Res<Vec<T>> {
    let Some(Value::Array(items)) = value else {
        return Err(expected(path, "array", value));
    };
    if items.len() > max {
        return Err(invalid(path, format!("too big: expected array to have <={max} items")));
    }
    items.iter().enumerate().map(|(i, v)| item(Some(v), &format!("{path}.{i}"))).collect()
}

/// `z.record(z.string().regex(key), z.string().max(max))`.
pub fn string_record(value: Option<&Value>, path: &str, key: &Regex, max: usize) -> Res<Map<String, Value>> {
    let Some(Value::Object(map)) = value else {
        return Err(expected(path, "record", value));
    };
    let mut out = Map::new();
    for name in js::keys(map) {
        if !key.is_match(name) {
            return Err(invalid(&format!("{path}.{name}"), "Invalid key in record"));
        }
        let text = string(map.get(name), &format!("{path}.{name}"), 0, max)?;
        out.insert(name.clone(), Value::String(text));
    }
    Ok(out)
}

pub fn join(path: &str, key: &str) -> String {
    if path.is_empty() { key.to_string() } else { format!("{path}.{key}") }
}
