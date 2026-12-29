//! Reading PMS payloads (`pms-records.ts`).

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::{Map, Value, json};

use crate::js::{self, Record};

static EMPTY: LazyLock<Record> = LazyLock::new(Map::new);

/// A nested PMS object; PHP encodes an empty map as `[]`.
pub fn record(value: Option<&Value>) -> &Record {
    match value {
        Some(Value::Object(map)) => map,
        _ => &EMPTY,
    }
}

/// PMS returns every scalar as a string; reference fields can come back as `{value,label}` objects.
pub fn field(record: &Record, key: &str) -> String {
    field_of(record.get(key))
}

/// `pmsField` on an arbitrary value (arrays read like JS objects).
pub fn field_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => js::number_to_string(n.as_f64().unwrap_or(f64::NAN)),
        Some(Value::Object(map)) if map.contains_key("value") => field_of(map.get("value")),
        _ => String::new(),
    }
}

/// `pmsField(value, key)` where `value` may be any JS value.
pub fn field_in(value: Option<&Value>, key: &str) -> String {
    field_of(js::get(value, key))
}

fn reference_label(record: &Record, key: &str) -> Option<String> {
    if let Some(Value::Object(map)) = record.get(key)
        && map.contains_key("label")
    {
        let label = field(map, "label");
        return (!label.is_empty()).then_some(label);
    }
    let label = field(record, &format!("{key}_label"));
    let label = if label.is_empty() { field(record, &format!("{key}_name")) } else { label };
    (!label.is_empty()).then_some(label)
}

/// PMS stores "0" for an empty reference.
fn reference_id(record: &Record, key: &str) -> Option<String> {
    let id = field(record, key);
    (!id.is_empty() && id != "0").then_some(id)
}

pub fn module_of(kind: &str) -> &'static str {
    if kind == "ticket" { "HelpDesk" } else { "ProjectTask" }
}

/// JS `encodeURIComponent`.
pub fn encode_uri_component(value: &str) -> String {
    const KEEP: &[u8] = b"-_.!~*'()";
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || KEEP.contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn record_url(base_url: &str, kind: &str, id: &str) -> String {
    format!(
        "{base_url}/index.php?module={}&view=Detail&record={}",
        module_of(kind),
        encode_uri_component(id)
    )
}

/// Maps a CloudWORK list row or retrieve payload; tickets and tasks name the same facts differently.
pub fn to_item(base_url: &str, kind: &str, record: &Record) -> Value {
    let ticket = kind == "ticket";
    let id = field(record, if ticket { "ticketid" } else { "projecttaskid" });
    let id = if id.is_empty() { field(record, "id") } else { id };
    let project_key = if ticket { "related_project" } else { "projectid" };
    let title = if ticket {
        let title = field(record, "ticket_title");
        if title.is_empty() { field(record, "label") } else { title }
    } else {
        field(record, "projecttaskname")
    };
    let hours = js::num_or_zero(Some(&Value::String(field(
        record,
        if ticket { "hours" } else { "projecttaskhours" },
    ))));
    json!({
        "kind": kind,
        "id": id,
        "number": field(record, if ticket { "ticket_no" } else { "projecttask_no" }),
        "title": title,
        "status": field(record, if ticket { "ticketstatus" } else { "projecttaskstatus" }),
        "priority": field(record, if ticket { "ticketpriorities" } else { "projecttaskpriority" }),
        "projectId": reference_id(record, project_key),
        "projectLabel": reference_label(record, project_key),
        "hours": js::num(hours),
        "url": record_url(base_url, kind, &id),
    })
}

/// `{value,label,color}` options of a PMS picklist.
pub fn to_status_options(raw: Option<&Value>) -> Vec<Value> {
    js::array(raw)
        .iter()
        .filter_map(|entry| {
            let Value::Object(record) = entry else {
                return None;
            };
            let value = field(record, "value");
            if value.is_empty() {
                return None;
            }
            let label = field(record, "label");
            let color = field(record, "color");
            Some(json!({
                "value": value,
                "label": if label.is_empty() { value.clone() } else { label },
                "color": if color.is_empty() { Value::Null } else { Value::String(color) },
            }))
        })
        .collect()
}

static HEAD_OPEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<(head|style|script)").unwrap());
static BR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>").unwrap());
static LI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<li[^>]*>").unwrap());
static BLOCK_END: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)</(p|div|ul|ol|tr|h[1-6])>").unwrap());
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static ENTITY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)&(#x[0-9a-f]+|#\d+|[a-z]+);").unwrap());
static TRAILING_SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t]+\n").unwrap());
static BLANK_LINES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").unwrap());

/// `<(head|style|script)[\s\S]*?<\/\1>`: the regex crate has no backreferences, so the closing tag
/// must name the opening one; scan forward to the first matching close.
fn strip_head_blocks(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    loop {
        let Some(m) = HEAD_OPEN.captures(rest) else {
            out.push_str(rest);
            return out;
        };
        let whole = m.get(0).unwrap();
        let name = m[1].to_ascii_lowercase();
        let after = &rest[whole.end()..];
        let close = Regex::new(&format!(r"(?i)</{name}>")).unwrap();
        match close.find(after) {
            Some(end) => {
                out.push_str(&rest[..whole.start()]);
                rest = &after[end.end()..];
            }
            None => {
                out.push_str(&rest[..whole.end()]);
                rest = after;
            }
        }
    }
}

/// Ticket and task descriptions are CKEditor HTML; the panel and agent prompts need plain text.
pub fn html_to_text(html: &str) -> String {
    let text = strip_head_blocks(html);
    let text = BR.replace_all(&text, "\n");
    let text = LI.replace_all(&text, "\n- ");
    let text = BLOCK_END.replace_all(&text, "\n");
    let text = TAG.replace_all(&text, "");
    let text = ENTITY.replace_all(&text, |caps: &Captures| {
        let code = &caps[1];
        let decoded = if let Some(hex) = code.strip_prefix("#x").or_else(|| code.strip_prefix("#X")) {
            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
        } else if let Some(dec) = code.strip_prefix('#') {
            dec.parse::<u32>().ok().and_then(char::from_u32)
        } else {
            match code.to_ascii_lowercase().as_str() {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => None,
            }
        };
        decoded.map_or_else(|| caps[0].to_string(), String::from)
    });
    let text = TRAILING_SPACE.replace_all(&text, "\n");
    let text = BLANK_LINES.replace_all(&text, "\n\n");
    js::trim(&text).to_string()
}

static FORMAT_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)</?(p|div|span|ul|ol|li|table|thead|tbody|tr|td|th|a|b|i|u|s|em|strong|font|img|h[1-6]|pre|code|blockquote|figure|hr|html|head|body|style)(\s[^>]*)?/?>",
    )
    .unwrap()
});
static BR_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>(\r?\n)?").unwrap());

/// A text field as a plain textarea edits it, and whether that drops HTML formatting. Text without
/// markup keeps everything typed, angle brackets included.
pub fn editable_text(raw: &str) -> (String, bool) {
    let text = BR_LINE.replace_all(raw, "\n");
    if FORMAT_TAG.is_match(&text) {
        return (html_to_text(&text), true);
    }
    (js::trim(&text).replace("\r\n", "\n"), false)
}

/// PMS business rules for task status moves: dates and progress follow the status.
pub fn task_status_fields(status: &str, today: &str) -> Record {
    let mut fields = Map::new();
    fields.insert("projecttaskstatus".into(), json!(status));
    match js::trim(status) {
        "In Progress" => {
            fields.insert("startdate".into(), json!(today));
            fields.insert("start_date_plan".into(), json!(today));
        }
        "Completed" | "Completed Late" => {
            fields.insert("enddate".into(), json!(today));
            fields.insert("end_date_plan".into(), json!(today));
            fields.insert("projecttaskprogress".into(), json!("100%"));
        }
        "Canceled" => {
            fields.insert("enddate".into(), json!(today));
            fields.insert("end_date_plan".into(), json!(today));
        }
        _ => {}
    }
    fields
}

/// ProjectTask fields to save: plan dates mirror the actual ones the caller set, then the status
/// rules fill whatever the caller left out. A bare progress number becomes the `N%` picklist value.
pub fn task_save_fields(fields: &Map<String, Value>, today: &str) -> Record {
    let mut data = fields.clone();
    let text = |key: &str| fields.get(key).and_then(Value::as_str).unwrap_or("");
    let progress = text("projecttaskprogress");
    if !progress.is_empty() && progress.bytes().all(|b| b.is_ascii_digit()) {
        data.insert("projecttaskprogress".into(), json!(format!("{progress}%")));
    }
    if !text("startdate").is_empty() && !fields.contains_key("start_date_plan") {
        data.insert("start_date_plan".into(), json!(text("startdate")));
    }
    if !text("enddate").is_empty() && !fields.contains_key("end_date_plan") {
        data.insert("end_date_plan".into(), json!(text("enddate")));
    }
    if !text("projecttaskstatus").is_empty() {
        for (key, value) in task_status_fields(text("projecttaskstatus"), today) {
            if !data.contains_key(&key) {
                data.insert(key, value);
            }
        }
    }
    data
}

/// First and last of YYYY-MM-DD dates; `None` when there are none.
pub fn date_span(dates: &[String]) -> Option<(String, String)> {
    let mut sorted: Vec<&String> = dates.iter().filter(|d| !d.is_empty()).collect();
    sorted.sort_by(|a, b| js::utf16_cmp(a, b));
    Some(((*sorted.first()?).clone(), (*sorted.last()?).clone()))
}

pub fn span_value(span: Option<(String, String)>) -> Value {
    span.map_or(Value::Null, |(start, end)| json!({ "start": start, "end": end }))
}

/// The record id an OpenAPI create returns, at the top level or inside `data`.
pub fn saved_record_id(payload: &Record) -> String {
    let data = record(payload.get("data"));
    [field(payload, "record_id"), field(data, "record_id"), field(data, "id")]
        .into_iter()
        .find(|id| !id.is_empty())
        .unwrap_or_default()
}

/// `id.replace(/^\d+x/, '')`: OpenAPI ids carry a module prefix like `17x`.
pub fn strip_ws_prefix(id: &str) -> String {
    let digits = id.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && id.as_bytes().get(digits) == Some(&b'x') {
        id[digits + 1..].to_string()
    } else {
        id.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(value: Value) -> Record {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn html_to_text_matches_ts_fixture() {
        let html = "<html><head><title></title></head><body><p>Data test:</p><ul><li>Tổ chức &quot;A&quot;</li>\
            <li>SĐT&nbsp;0123</li></ul>Line&#39;s end<br />next &amp; &#x41;</body></html>";
        assert_eq!(html_to_text(html), "Data test:\n\n- Tổ chức \"A\"\n- SĐT 0123\nLine's end\nnext & A");
    }

    #[test]
    fn task_status_rules() {
        assert_eq!(
            Value::Object(task_status_fields("In Progress", "2026-11-03")),
            json!({"projecttaskstatus":"In Progress","startdate":"2026-11-03","start_date_plan":"2026-11-03"})
        );
        assert_eq!(
            Value::Object(task_status_fields("Completed", "2026-11-03")),
            json!({"projecttaskstatus":"Completed","enddate":"2026-11-03","end_date_plan":"2026-11-03","projecttaskprogress":"100%"})
        );
        assert_eq!(
            Value::Object(task_status_fields("Canceled ", "2026-11-03")),
            json!({"projecttaskstatus":"Canceled ","enddate":"2026-11-03","end_date_plan":"2026-11-03"})
        );
        assert_eq!(Value::Object(task_status_fields("Testing", "2026-11-03")), json!({"projecttaskstatus":"Testing"}));
    }

    #[test]
    fn to_item_maps_ticket_and_task() {
        let item = to_item(
            "https://pms.example",
            "ticket",
            &obj(json!({"id":"15","ticket_no":"#27353","ticket_title":"Popup","label":"ignored","ticketstatus":"Assigned","ticketpriorities":"High","related_project":"0","hours":"1.50"})),
        );
        assert_eq!(
            item,
            json!({"kind":"ticket","id":"15","number":"#27353","title":"Popup","status":"Assigned","priority":"High","projectId":null,"projectLabel":null,"hours":1.5,"url":"https://pms.example/index.php?module=HelpDesk&view=Detail&record=15"})
        );
        let task = to_item(
            "https://pms.example",
            "task",
            &obj(json!({"projecttaskid":"99","projecttaskname":"Fix cron","projecttaskstatus":"In Progress","projectid":"7","projectid_label":"Nova","projecttaskhours":"0"})),
        );
        assert_eq!(task["id"], "99");
        assert_eq!(task["number"], "");
        assert_eq!(task["projectId"], "7");
        assert_eq!(task["projectLabel"], "Nova");
    }

    #[test]
    fn task_save_field_rules() {
        let f = |v: Value| task_save_fields(v.as_object().unwrap(), "2026-12-08");
        assert_eq!(
            Value::Object(f(json!({"projecttaskstatus":"In Progress","startdate":"2026-12-01"}))),
            json!({"projecttaskstatus":"In Progress","startdate":"2026-12-01","start_date_plan":"2026-12-01"})
        );
        assert_eq!(
            Value::Object(f(json!({"startdate":"2026-12-01","enddate":"2026-12-03","end_date_plan":"2026-12-20"}))),
            json!({"startdate":"2026-12-01","enddate":"2026-12-03","start_date_plan":"2026-12-01","end_date_plan":"2026-12-20"})
        );
        assert_eq!(
            Value::Object(f(json!({"projecttaskstatus":"Completed","projecttaskprogress":"80"}))),
            json!({"projecttaskstatus":"Completed","projecttaskprogress":"80%","enddate":"2026-12-08","end_date_plan":"2026-12-08"})
        );
    }

    #[test]
    fn editable_text_keeps_plain_text_and_flags_markup() {
        let plain = |text: &str| (text.to_string(), false);
        assert_eq!(editable_text("List<String> a < b\r\n\r\n\r\n  x"), plain("List<String> a < b\n\n\n  x"));
        assert_eq!(editable_text("one<br />\ntwo<br>three"), plain("one\ntwo\nthree"));
        assert_eq!(editable_text("<p>one</p><p>two</p>"), ("one\ntwo".to_string(), true));
        assert_eq!(editable_text(""), plain(""));
    }

    #[test]
    fn date_spans() {
        let dates = ["2026-12-04", "", "2026-11-26", "2026-12-01"].map(String::from);
        assert_eq!(date_span(&dates), Some(("2026-11-26".into(), "2026-12-04".into())));
        assert_eq!(date_span(&[String::new()]), None);
    }
}
