//! JavaScript semantics the TS implementation relies on: an ordered JSON value, a port of
//! `jsonc-parser`'s `parse` (first error code only), `String(value)`, Node's posix path helpers
//! and POSIX shell quoting.

/// A JSON value with JS object key order (array-index keys first, then insertion order).
#[derive(Clone, Debug, PartialEq)]
pub enum Jv {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Jv>),
    Obj(Vec<(String, Jv)>),
}

impl Jv {
    pub fn get(&self, key: &str) -> Option<&Jv> {
        match self {
            Jv::Obj(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// `typeof`-like name zod v4 prints after "received".
    pub fn zod_type(&self) -> &'static str {
        match self {
            Jv::Null => "null",
            Jv::Bool(_) => "boolean",
            Jv::Num(n) if n.is_nan() => "NaN",
            Jv::Num(_) => "number",
            Jv::Str(_) => "string",
            Jv::Arr(_) => "array",
            Jv::Obj(_) => "object",
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Jv::Null => serde_json::Value::Null,
            Jv::Bool(b) => serde_json::Value::Bool(*b),
            Jv::Num(n) => number_to_json(*n),
            Jv::Str(s) => serde_json::Value::String(s.clone()),
            Jv::Arr(items) => serde_json::Value::Array(items.iter().map(Jv::to_json).collect()),
            Jv::Obj(entries) => serde_json::Value::Object(
                entries.iter().map(|(k, v)| (k.clone(), v.to_json())).collect(),
            ),
        }
    }

    pub fn from_json(value: &serde_json::Value) -> Jv {
        match value {
            serde_json::Value::Null => Jv::Null,
            serde_json::Value::Bool(b) => Jv::Bool(*b),
            serde_json::Value::Number(n) => Jv::Num(n.as_f64().unwrap_or(f64::NAN)),
            serde_json::Value::String(s) => Jv::Str(s.clone()),
            serde_json::Value::Array(items) => Jv::Arr(items.iter().map(Jv::from_json).collect()),
            serde_json::Value::Object(map) => {
                let mut entries = Vec::new();
                for (k, v) in map {
                    obj_insert(&mut entries, k.clone(), Jv::from_json(v));
                }
                Jv::Obj(entries)
            }
        }
    }
}

pub fn number_to_json(n: f64) -> serde_json::Value {
    if n.fract() == 0.0 && n.abs() < 9.007_199_254_740_992e15 {
        serde_json::Value::from(n as i64)
    } else {
        serde_json::Number::from_f64(n).map_or(serde_json::Value::Null, serde_json::Value::Number)
    }
}

/// JS `[[Set]]` on a plain object: an existing key keeps its position, array-index keys sort first.
pub fn obj_insert(entries: &mut Vec<(String, Jv)>, key: String, value: Jv) {
    if let Some(slot) = entries.iter_mut().find(|(k, _)| *k == key) {
        slot.1 = value;
        return;
    }
    match array_index(&key) {
        Some(index) => {
            let at = entries
                .iter()
                .position(|(k, _)| array_index(k).is_none_or(|other| other > index))
                .unwrap_or(entries.len());
            entries.insert(at, (key, value));
        }
        None => entries.push((key, value)),
    }
}

fn array_index(key: &str) -> Option<u32> {
    let n: u32 = key.parse().ok()?;
    (n != u32::MAX && n.to_string() == key).then_some(n)
}

/// Deserializes any JSON into an ordered [`Jv`] (used with serde_json for strict `JSON.parse`).
impl<'de> serde::Deserialize<'de> for Jv {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Jv;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON")
            }
            fn visit_unit<E>(self) -> Result<Jv, E> {
                Ok(Jv::Null)
            }
            fn visit_bool<E>(self, v: bool) -> Result<Jv, E> {
                Ok(Jv::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Jv, E> {
                Ok(Jv::Num(v as f64))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Jv, E> {
                Ok(Jv::Num(v as f64))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Jv, E> {
                Ok(Jv::Num(v))
            }
            fn visit_str<E>(self, v: &str) -> Result<Jv, E> {
                Ok(Jv::Str(v.to_owned()))
            }
            fn visit_string<E>(self, v: String) -> Result<Jv, E> {
                Ok(Jv::Str(v))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Jv, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Jv::Arr(items))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Jv, A::Error> {
                let mut entries = Vec::new();
                while let Some((k, v)) = map.next_entry::<String, Jv>()? {
                    obj_insert(&mut entries, k, v);
                }
                Ok(Jv::Obj(entries))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// JS `String(value)` for an IPC argument.
pub fn js_string(value: Option<&serde_json::Value>) -> String {
    match value {
        None => "undefined".into(),
        Some(serde_json::Value::Null) => "null".into(),
        Some(serde_json::Value::Bool(b)) => b.to_string(),
        Some(serde_json::Value::Number(n)) => match n.as_f64() {
            Some(f) => js_number_string(f),
            None => n.to_string(),
        },
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                serde_json::Value::Null => String::new(),
                other => js_string(Some(other)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(serde_json::Value::Object(_)) => "[object Object]".into(),
    }
}

pub fn js_number_string(n: f64) -> String {
    if n.is_nan() {
        "NaN".into()
    } else if n.is_infinite() {
        if n > 0.0 { "Infinity".into() } else { "-Infinity".into() }
    } else if n.fract() == 0.0 && n.abs() < 1e21 {
        format!("{}", n as i128)
    } else {
        format!("{n}")
    }
}

// ---------------------------------------------------------------------------------------------
// jsonc-parser 3.3.1 `parse(text, errors, { allowTrailingComma: true })`, stopping at the first
// error, which is the only one the TS reports.

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tok {
    OpenBrace,
    CloseBrace,
    OpenBracket,
    CloseBracket,
    Comma,
    Colon,
    Null,
    True,
    False,
    Str,
    Num,
    LineComment,
    BlockComment,
    LineBreak,
    Trivia,
    Unknown,
    Eof,
}

#[derive(Clone, Copy, PartialEq)]
enum ScanError {
    None,
    UnexpectedEndOfComment,
    UnexpectedEndOfString,
    UnexpectedEndOfNumber,
    InvalidUnicode,
    InvalidEscapeCharacter,
    InvalidCharacter,
}

struct Scanner<'a> {
    text: &'a [u16],
    pos: usize,
    value: Vec<u16>,
    token: Tok,
    error: ScanError,
}

fn is_ws(ch: u16) -> bool {
    ch == 32 || ch == 9
}
fn is_lb(ch: u16) -> bool {
    ch == 10 || ch == 13
}
fn is_digit(ch: u16) -> bool {
    (48..=57).contains(&ch)
}

impl Scanner<'_> {
    fn at(&self, pos: usize) -> u16 {
        // charCodeAt past the end is NaN, which never equals a code.
        self.text.get(pos).copied().unwrap_or(u16::MAX)
    }

    fn scan_hex(&mut self, count: usize) -> i64 {
        let mut digits = 0;
        let mut value: i64 = 0;
        while digits < count {
            let ch = self.at(self.pos);
            let d = match ch {
                48..=57 => ch - 48,
                65..=70 => ch - 65 + 10,
                97..=102 => ch - 97 + 10,
                _ => break,
            };
            value = value * 16 + i64::from(d);
            self.pos += 1;
            digits += 1;
        }
        if digits < count { -1 } else { value }
    }

    fn scan_number(&mut self) -> Vec<u16> {
        let start = self.pos;
        let len = self.text.len();
        if self.at(self.pos) == 48 {
            self.pos += 1;
        } else {
            self.pos += 1;
            while self.pos < len && is_digit(self.at(self.pos)) {
                self.pos += 1;
            }
        }
        if self.pos < len && self.at(self.pos) == 46 {
            self.pos += 1;
            if self.pos < len && is_digit(self.at(self.pos)) {
                self.pos += 1;
                while self.pos < len && is_digit(self.at(self.pos)) {
                    self.pos += 1;
                }
            } else {
                self.error = ScanError::UnexpectedEndOfNumber;
                return self.text[start..self.pos].to_vec();
            }
        }
        let mut end = self.pos;
        if self.pos < len && (self.at(self.pos) == 69 || self.at(self.pos) == 101) {
            self.pos += 1;
            if (self.pos < len && self.at(self.pos) == 43) || self.at(self.pos) == 45 {
                self.pos += 1;
            }
            if self.pos < len && is_digit(self.at(self.pos)) {
                self.pos += 1;
                while self.pos < len && is_digit(self.at(self.pos)) {
                    self.pos += 1;
                }
                end = self.pos;
            } else {
                self.error = ScanError::UnexpectedEndOfNumber;
            }
        }
        self.text[start..end].to_vec()
    }

    fn scan_string(&mut self) -> Vec<u16> {
        let len = self.text.len();
        let mut result = Vec::new();
        let mut start = self.pos;
        loop {
            if self.pos >= len {
                result.extend_from_slice(&self.text[start..self.pos]);
                self.error = ScanError::UnexpectedEndOfString;
                break;
            }
            let ch = self.at(self.pos);
            if ch == 34 {
                result.extend_from_slice(&self.text[start..self.pos]);
                self.pos += 1;
                break;
            }
            if ch == 92 {
                result.extend_from_slice(&self.text[start..self.pos]);
                self.pos += 1;
                if self.pos >= len {
                    self.error = ScanError::UnexpectedEndOfString;
                    break;
                }
                let ch2 = self.at(self.pos);
                self.pos += 1;
                match ch2 {
                    34 => result.push(34),
                    92 => result.push(92),
                    47 => result.push(47),
                    98 => result.push(8),
                    102 => result.push(12),
                    110 => result.push(10),
                    114 => result.push(13),
                    116 => result.push(9),
                    117 => {
                        let ch3 = self.scan_hex(4);
                        if ch3 >= 0 {
                            result.push(ch3 as u16);
                        } else {
                            self.error = ScanError::InvalidUnicode;
                        }
                    }
                    _ => self.error = ScanError::InvalidEscapeCharacter,
                }
                start = self.pos;
                continue;
            }
            if ch <= 0x1f {
                if is_lb(ch) {
                    result.extend_from_slice(&self.text[start..self.pos]);
                    self.error = ScanError::UnexpectedEndOfString;
                    break;
                }
                self.error = ScanError::InvalidCharacter;
            }
            self.pos += 1;
        }
        result
    }

    fn is_unknown_content(ch: u16) -> bool {
        !(is_ws(ch) || is_lb(ch) || matches!(ch, 125 | 93 | 123 | 91 | 34 | 58 | 44 | 47))
    }

    fn scan(&mut self) -> Tok {
        self.value.clear();
        self.error = ScanError::None;
        let len = self.text.len();
        let token_offset = self.pos;
        if self.pos >= len {
            self.token = Tok::Eof;
            return self.token;
        }
        let mut code = self.at(self.pos);
        if is_ws(code) {
            loop {
                self.pos += 1;
                code = self.at(self.pos);
                if !is_ws(code) {
                    break;
                }
            }
            self.token = Tok::Trivia;
            return self.token;
        }
        if is_lb(code) {
            self.pos += 1;
            if code == 13 && self.at(self.pos) == 10 {
                self.pos += 1;
            }
            self.token = Tok::LineBreak;
            return self.token;
        }
        self.token = match code {
            123 => {
                self.pos += 1;
                Tok::OpenBrace
            }
            125 => {
                self.pos += 1;
                Tok::CloseBrace
            }
            91 => {
                self.pos += 1;
                Tok::OpenBracket
            }
            93 => {
                self.pos += 1;
                Tok::CloseBracket
            }
            58 => {
                self.pos += 1;
                Tok::Colon
            }
            44 => {
                self.pos += 1;
                Tok::Comma
            }
            34 => {
                self.pos += 1;
                self.value = self.scan_string();
                Tok::Str
            }
            47 => {
                if self.at(self.pos + 1) == 47 {
                    self.pos += 2;
                    while self.pos < len && !is_lb(self.at(self.pos)) {
                        self.pos += 1;
                    }
                    Tok::LineComment
                } else if self.at(self.pos + 1) == 42 {
                    self.pos += 2;
                    let safe_length = len.saturating_sub(1);
                    let mut closed = false;
                    while self.pos < safe_length {
                        let ch = self.at(self.pos);
                        if ch == 42 && self.at(self.pos + 1) == 47 {
                            self.pos += 2;
                            closed = true;
                            break;
                        }
                        self.pos += 1;
                        if ch == 13 && self.at(self.pos) == 10 {
                            self.pos += 1;
                        }
                    }
                    if !closed {
                        self.pos += 1;
                        self.error = ScanError::UnexpectedEndOfComment;
                    }
                    Tok::BlockComment
                } else {
                    self.pos += 1;
                    Tok::Unknown
                }
            }
            45 => {
                self.value.push(code);
                self.pos += 1;
                if self.pos == len || !is_digit(self.at(self.pos)) {
                    Tok::Unknown
                } else {
                    let number = self.scan_number();
                    self.value.extend(number);
                    Tok::Num
                }
            }
            48..=57 => {
                let number = self.scan_number();
                self.value.extend(number);
                Tok::Num
            }
            _ => {
                while self.pos < len && Self::is_unknown_content(code) {
                    self.pos += 1;
                    code = self.at(self.pos);
                }
                if token_offset != self.pos {
                    self.value = self.text[token_offset..self.pos].to_vec();
                    match String::from_utf16_lossy(&self.value).as_str() {
                        "true" => Tok::True,
                        "false" => Tok::False,
                        "null" => Tok::Null,
                        _ => Tok::Unknown,
                    }
                } else {
                    self.pos += 1;
                    Tok::Unknown
                }
            }
        };
        self.token
    }
}

struct JsoncParser<'a> {
    scanner: Scanner<'a>,
}

type PResult<T> = Result<T, &'static str>;

impl JsoncParser<'_> {
    fn scan_next(&mut self) -> PResult<Tok> {
        loop {
            let token = self.scanner.scan();
            match self.scanner.error {
                ScanError::InvalidUnicode => return Err("InvalidUnicode"),
                ScanError::InvalidEscapeCharacter => return Err("InvalidEscapeCharacter"),
                ScanError::UnexpectedEndOfNumber => return Err("UnexpectedEndOfNumber"),
                ScanError::UnexpectedEndOfComment => return Err("UnexpectedEndOfComment"),
                ScanError::UnexpectedEndOfString => return Err("UnexpectedEndOfString"),
                ScanError::InvalidCharacter => return Err("InvalidCharacter"),
                ScanError::None => {}
            }
            match token {
                Tok::LineComment | Tok::BlockComment | Tok::Trivia | Tok::LineBreak => {}
                Tok::Unknown => return Err("InvalidSymbol"),
                other => return Ok(other),
            }
        }
    }

    fn token(&self) -> Tok {
        self.scanner.token
    }

    fn parse_value(&mut self) -> PResult<Option<Jv>> {
        match self.token() {
            Tok::OpenBracket => self.parse_array().map(Some),
            Tok::OpenBrace => self.parse_object().map(Some),
            Tok::Str => {
                let value = String::from_utf16_lossy(&self.scanner.value);
                self.scan_next()?;
                Ok(Some(Jv::Str(value)))
            }
            Tok::Num => {
                let text = String::from_utf16_lossy(&self.scanner.value);
                let value: f64 = text.parse().map_err(|_| "InvalidNumberFormat")?;
                self.scan_next()?;
                Ok(Some(Jv::Num(value)))
            }
            Tok::Null => {
                self.scan_next()?;
                Ok(Some(Jv::Null))
            }
            Tok::True => {
                self.scan_next()?;
                Ok(Some(Jv::Bool(true)))
            }
            Tok::False => {
                self.scan_next()?;
                Ok(Some(Jv::Bool(false)))
            }
            _ => Ok(None),
        }
    }

    fn parse_object(&mut self) -> PResult<Jv> {
        let mut entries = Vec::new();
        self.scan_next()?;
        let mut needs_comma = false;
        while self.token() != Tok::CloseBrace && self.token() != Tok::Eof {
            if self.token() == Tok::Comma {
                if !needs_comma {
                    return Err("ValueExpected");
                }
                self.scan_next()?;
                if self.token() == Tok::CloseBrace {
                    break;
                }
            } else if needs_comma {
                return Err("CommaExpected");
            }
            if self.token() != Tok::Str {
                return Err("PropertyNameExpected");
            }
            let key = String::from_utf16_lossy(&self.scanner.value);
            self.scan_next()?;
            if self.token() != Tok::Colon {
                return Err("ColonExpected");
            }
            self.scan_next()?;
            match self.parse_value()? {
                Some(value) => obj_insert(&mut entries, key, value),
                None => return Err("ValueExpected"),
            }
            needs_comma = true;
        }
        if self.token() != Tok::CloseBrace {
            return Err("CloseBraceExpected");
        }
        self.scan_next()?;
        Ok(Jv::Obj(entries))
    }

    fn parse_array(&mut self) -> PResult<Jv> {
        let mut items = Vec::new();
        self.scan_next()?;
        let mut needs_comma = false;
        while self.token() != Tok::CloseBracket && self.token() != Tok::Eof {
            if self.token() == Tok::Comma {
                if !needs_comma {
                    return Err("ValueExpected");
                }
                self.scan_next()?;
                if self.token() == Tok::CloseBracket {
                    break;
                }
            } else if needs_comma {
                return Err("CommaExpected");
            }
            match self.parse_value()? {
                Some(value) => items.push(value),
                None => return Err("ValueExpected"),
            }
            needs_comma = true;
        }
        if self.token() != Tok::CloseBracket {
            return Err("CloseBracketExpected");
        }
        self.scan_next()?;
        Ok(Jv::Arr(items))
    }
}

/// `parse(text, errors, { allowTrailingComma: true })`; Err is `printParseErrorCode` of the first error.
pub fn parse_jsonc(text: &str) -> Result<Jv, &'static str> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut parser = JsoncParser {
        scanner: Scanner { text: &units, pos: 0, value: Vec::new(), token: Tok::Unknown, error: ScanError::None },
    };
    parser.scan_next()?;
    if parser.token() == Tok::Eof {
        return Err("ValueExpected");
    }
    let value = parser.parse_value()?.ok_or("ValueExpected")?;
    if parser.token() != Tok::Eof {
        return Err("EndOfFileExpected");
    }
    Ok(value)
}

// ---------------------------------------------------------------------------------------------
// Node `path.posix` helpers.

fn normalize_segments(path: &str, allow_above_root: bool) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|last| *last != "..") {
                    out.pop();
                } else if allow_above_root {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// `path.posix.normalize`.
pub fn posix_normalize(path: &str) -> String {
    if path.is_empty() {
        return ".".into();
    }
    let absolute = path.starts_with('/');
    let trailing = path.ends_with('/');
    let mut body = normalize_segments(path, !absolute).join("/");
    if body.is_empty() && !absolute {
        body = ".".into();
    }
    if !body.is_empty() && trailing {
        body.push('/');
    }
    if absolute { format!("/{body}") } else { body }
}

/// `path.posix.join`.
pub fn posix_join(parts: &[&str]) -> String {
    let joined = parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join("/");
    if joined.is_empty() { ".".into() } else { posix_normalize(&joined) }
}

/// `path.posix.resolve` against the process cwd.
pub fn posix_resolve(path: &str) -> String {
    let absolute = if path.starts_with('/') {
        path.to_owned()
    } else {
        let cwd = std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "/".into());
        format!("{cwd}/{path}")
    };
    format!("/{}", normalize_segments(&absolute, false).join("/"))
}

/// `path.posix.relative`.
pub fn posix_relative(from: &str, to: &str) -> String {
    let from = posix_resolve(from);
    let to = posix_resolve(to);
    if from == to {
        return String::new();
    }
    let from_parts: Vec<&str> = from.split('/').filter(|s| !s.is_empty()).collect();
    let to_parts: Vec<&str> = to.split('/').filter(|s| !s.is_empty()).collect();
    let common = from_parts.iter().zip(&to_parts).take_while(|(a, b)| a == b).count();
    let mut out: Vec<&str> = vec![".."; from_parts.len() - common];
    out.extend(&to_parts[common..]);
    out.join("/")
}

/// `path.posix.dirname`.
pub fn posix_dirname(path: &str) -> String {
    if path.is_empty() {
        return ".".into();
    }
    let bytes = path.as_bytes();
    let has_root = bytes[0] == b'/';
    let mut end: Option<usize> = None;
    let mut matched_slash = true;
    for i in (1..bytes.len()).rev() {
        if bytes[i] == b'/' {
            if !matched_slash {
                end = Some(i);
                break;
            }
        } else {
            matched_slash = false;
        }
    }
    match end {
        None => if has_root { "/".into() } else { ".".into() },
        Some(1) if has_root => "//".into(),
        Some(e) => path[..e].to_owned(),
    }
}

/// `path.posix.basename` (no extension argument).
pub fn posix_basename(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed.rsplit('/').next().unwrap_or("").to_owned()
}

// ---------------------------------------------------------------------------------------------
// shell-argument-quoting.ts

pub fn quote_posix_shell(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub fn is_plain_shell_word(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'@' | b':' | b'-'))
}

pub fn quote_posix_shell_unless_plain(value: &str) -> String {
    if is_plain_shell_word(value) { value.to_owned() } else { quote_posix_shell(value) }
}

/// The message `JSON.parse(text)` throws in V8 (Node 22+), or None when `text` is valid JSON.
pub fn json_parse_error(text: &str) -> Option<String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut parser = V8JsonCheck { s: &units, pos: 0 };
    parser.value().and_then(|()| {
        parser.skip_whitespace();
        match parser.peek() {
            None => Ok(()),
            Some(_) => Err(V8JsonError::Message("Unexpected non-whitespace character after JSON")),
        }
    }).err().map(|error| parser.message(error, text))
}

enum V8JsonError {
    /// A specific template (the text before "at position"), reported at the cursor.
    Message(&'static str),
    /// No specific template: the message depends on the token at the cursor.
    Token,
}

struct V8JsonCheck<'a> {
    s: &'a [u16],
    pos: usize,
}

impl V8JsonCheck<'_> {
    fn peek(&self) -> Option<u16> {
        self.s.get(self.pos).copied()
    }

    fn is_digit(c: Option<u16>) -> bool {
        c.is_some_and(|c| (u16::from(b'0')..=u16::from(b'9')).contains(&c))
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(0x20 | 0x09 | 0x0a | 0x0d)) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, c: u8, message: &'static str) -> Result<(), V8JsonError> {
        self.skip_whitespace();
        if self.peek() == Some(u16::from(c)) {
            self.pos += 1;
            Ok(())
        } else {
            Err(V8JsonError::Message(message))
        }
    }

    fn value(&mut self) -> Result<(), V8JsonError> {
        self.skip_whitespace();
        let Some(c) = self.peek() else { return Err(V8JsonError::Token) };
        match u8::try_from(c).unwrap_or(0) {
            b'"' => {
                self.pos += 1;
                self.string()
            }
            b'-' | b'0'..=b'9' => self.number(),
            b'{' => {
                self.pos += 1;
                self.skip_whitespace();
                if self.peek() == Some(u16::from(b'}')) {
                    self.pos += 1;
                    return Ok(());
                }
                self.expect(b'"', "Expected property name or '}' in JSON")?;
                loop {
                    self.string()?;
                    self.expect(b':', "Expected ':' after property name in JSON")?;
                    self.value()?;
                    self.skip_whitespace();
                    match self.peek().and_then(|c| u8::try_from(c).ok()) {
                        Some(b',') => {
                            self.pos += 1;
                            self.expect(b'"', "Expected double-quoted property name in JSON")?;
                        }
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err(V8JsonError::Message("Expected ',' or '}' after property value in JSON")),
                    }
                }
            }
            b'[' => {
                self.pos += 1;
                self.skip_whitespace();
                if self.peek() == Some(u16::from(b']')) {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.value()?;
                    self.skip_whitespace();
                    match self.peek().and_then(|c| u8::try_from(c).ok()) {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err(V8JsonError::Message("Expected ',' or ']' after array element in JSON")),
                    }
                }
            }
            b't' => self.literal("true"),
            b'f' => self.literal("false"),
            b'n' => self.literal("null"),
            _ => Err(V8JsonError::Token),
        }
    }

    fn literal(&mut self, word: &str) -> Result<(), V8JsonError> {
        for expected in word.bytes() {
            if self.peek() != Some(u16::from(expected)) {
                return Err(V8JsonError::Token);
            }
            self.pos += 1;
        }
        Ok(())
    }

    /// After the opening quote.
    fn string(&mut self) -> Result<(), V8JsonError> {
        loop {
            let Some(c) = self.peek() else { return Err(V8JsonError::Message("Unterminated string in JSON")) };
            match c {
                0x22 => {
                    self.pos += 1;
                    return Ok(());
                }
                0x00..=0x1f => return Err(V8JsonError::Message("Bad control character in string literal in JSON")),
                0x5c => {
                    self.pos += 1;
                    let Some(escape) = self.peek() else { return Err(V8JsonError::Token) };
                    match u8::try_from(escape).unwrap_or(0) {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => self.pos += 1,
                        b'u' => {
                            self.pos += 1;
                            for _ in 0..4 {
                                if !self.peek().is_some_and(|h| char::from_u32(u32::from(h)).is_some_and(|h| h.is_ascii_hexdigit())) {
                                    return Err(V8JsonError::Message("Bad Unicode escape in JSON"));
                                }
                                self.pos += 1;
                            }
                        }
                        _ => return Err(V8JsonError::Message("Bad escaped character in JSON")),
                    }
                }
                _ => self.pos += 1,
            }
        }
    }

    fn number(&mut self) -> Result<(), V8JsonError> {
        if self.peek() == Some(u16::from(b'-')) {
            self.pos += 1;
            if !Self::is_digit(self.peek()) {
                return Err(V8JsonError::Message("No number after minus sign in JSON"));
            }
        }
        if self.peek() == Some(u16::from(b'0')) {
            self.pos += 1;
            if Self::is_digit(self.peek()) {
                return Err(V8JsonError::Token);
            }
        } else {
            while Self::is_digit(self.peek()) {
                self.pos += 1;
            }
        }
        if self.peek() == Some(u16::from(b'.')) {
            self.pos += 1;
            if !Self::is_digit(self.peek()) {
                return Err(V8JsonError::Message("Unterminated fractional number in JSON"));
            }
            while Self::is_digit(self.peek()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(0x65 | 0x45)) {
            self.pos += 1;
            if matches!(self.peek(), Some(0x2b | 0x2d)) {
                self.pos += 1;
            }
            if !Self::is_digit(self.peek()) {
                return Err(V8JsonError::Message("Exponent part is missing a number in JSON"));
            }
            while Self::is_digit(self.peek()) {
                self.pos += 1;
            }
        }
        Ok(())
    }

    fn at_position(&self, template: &str) -> String {
        let (mut line, mut column) = (1, 1);
        let mut i = 0;
        while i < self.pos {
            match self.s[i] {
                0x0d if self.s.get(i + 1) == Some(&0x0a) && i + 1 < self.pos => {
                    i += 1;
                    line += 1;
                    column = 1;
                }
                0x0a | 0x0d => {
                    line += 1;
                    column = 1;
                }
                _ => column += 1,
            }
            i += 1;
        }
        format!("{template} at position {} (line {line} column {column})", self.pos)
    }

    fn message(&self, error: V8JsonError, text: &str) -> String {
        const CONTEXT: usize = 10;
        match error {
            V8JsonError::Message(template) => self.at_position(template),
            V8JsonError::Token => match self.peek() {
                None => "Unexpected end of JSON input".into(),
                Some(0x22) => self.at_position("Unexpected string in JSON"),
                Some(c) if c == u16::from(b'-') || Self::is_digit(Some(c)) => self.at_position("Unexpected number in JSON"),
                Some(c) => {
                    if matches!(text, "undefined" | "NaN" | "Infinity" | "[object Object]") {
                        return format!("\"{text}\" is not valid JSON");
                    }
                    let token = String::from_utf16_lossy(&[c]);
                    let len = self.s.len();
                    let slice = |from: usize, to: usize| String::from_utf16_lossy(&self.s[from..to.min(len)]);
                    if len < CONTEXT * 2 + 1 {
                        format!("Unexpected token '{token}', \"{text}\" is not valid JSON")
                    } else if self.pos < CONTEXT {
                        format!("Unexpected token '{token}', \"{}\"... is not valid JSON", slice(0, self.pos + CONTEXT))
                    } else if self.pos < len - CONTEXT {
                        format!("Unexpected token '{token}', ...\"{}\"... is not valid JSON", slice(self.pos - CONTEXT, self.pos + CONTEXT))
                    } else {
                        format!("Unexpected token '{token}', ...\"{}\" is not valid JSON", slice(self.pos - CONTEXT, len))
                    }
                }
            },
        }
    }
}
