//! Text output of `zerux pms`: the same lines the source CLI prints, with JavaScript's value-to-text rules
//! (`${value}`, `a || b`, `a ?? b`, `JSON.stringify(value, null, 2)`).

use serde_json::{Map, Value};

/// `${value}` in a JavaScript template; `None` is `undefined`.
pub fn js(value: Option<&Value>) -> String {
    match value {
        None => "undefined".into(),
        Some(Value::Null) => "null".into(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => js_number(n),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| if item.is_null() { String::new() } else { js(Some(item)) })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".into(),
    }
}

fn js_number(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    if let Some(u) = n.as_u64() {
        return u.to_string();
    }
    let f = n.as_f64().unwrap_or(0.0);
    if f == 0.0 {
        return "0".into();
    }
    if f.fract() == 0.0 && f.abs() < 1e21 {
        return format!("{f:.0}");
    }
    if (1e-6..1e21).contains(&f.abs()) {
        return f.to_string();
    }
    let exp = format!("{f:e}");
    match exp.split_once('e') {
        Some((mantissa, power)) if !power.starts_with('-') => format!("{mantissa}e+{power}"),
        _ => exp,
    }
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `${a || b}`.
fn or(a: Option<&Value>, b: &str) -> String {
    if truthy(a) { js(a) } else { b.to_string() }
}

/// `${a ?? b}`.
fn nullish(a: Option<&Value>, b: &str) -> String {
    match a {
        None | Some(Value::Null) => b.to_string(),
        some => js(some),
    }
}

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key)
}

fn text(value: &Value, key: &str) -> String {
    js(value.get(key))
}

fn items(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// Integral floats print as integers, as in JavaScript, where there is one number type.
fn js_numbers(value: &Value) -> Value {
    match value {
        Value::Number(n) if n.as_i64().is_none() && n.as_u64().is_none() => {
            let f = n.as_f64().unwrap_or(0.0);
            if f.fract() == 0.0 && f.abs() < 9.007_199_254_740_992e15 {
                Value::from(f as i64)
            } else {
                value.clone()
            }
        }
        Value::Array(items) => Value::Array(items.iter().map(js_numbers).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), js_numbers(v))).collect::<Map<_, _>>()),
        _ => value.clone(),
    }
}

/// `JSON.stringify(value, null, 2)`.
pub fn pretty_json(value: &Value) -> String {
    serde_json::to_string_pretty(&js_numbers(value)).unwrap_or_default()
}

pub fn detail(item: &Value) -> String {
    let noun = if item.get("kind").and_then(Value::as_str) == Some("ticket") { "Ticket" } else { "Task" };
    let number = if truthy(get(item, "number")) { text(item, "number") } else { text(item, "id") };
    let mut lines = vec![
        format!("{noun} {number}: {}", text(item, "title")),
        format!("URL: {}", text(item, "url")),
        format!(
            "Status: {} · Priority: {} · Category: {}",
            text(item, "status"),
            or(get(item, "priority"), "-"),
            or(get(item, "category"), "-")
        ),
        format!(
            "Project: {} · Logged: {}h · Created: {}",
            nullish(get(item, "projectLabel"), "-"),
            text(item, "hours"),
            text(item, "createdTime")
        ),
    ];
    for section in items(get(item, "sections")) {
        lines.push(String::new());
        lines.push(format!("## {}", text(section, "key")));
        lines.push(text(section, "text"));
    }
    let images = items(item.get("ticket").and_then(|ticket| ticket.get("images")));
    if !images.is_empty() {
        lines.push(String::new());
        lines.push(format!("## images (zerux pms images {} downloads them)", text(item, "id")));
        lines.extend(images.iter().map(|image| format!("- {}: {}", text(image, "name"), text(image, "url"))));
    }
    let next = items(get(item, "nextStatuses"));
    if !next.is_empty() {
        let values: Vec<String> = next.iter().map(|option| text(option, "value")).collect();
        lines.push(String::new());
        lines.push(format!("Next statuses: {}", values.join(", ")));
    }
    lines.join("\n")
}

fn more(result: &Value) -> String {
    match get(result, "nextOffset") {
        None | Some(Value::Null) => String::new(),
        next => format!("\n… more with --offset {}", js(next)),
    }
}

fn rows_or(rows: Vec<String>, empty: &str) -> String {
    if rows.is_empty() { empty.to_string() } else { rows.join("\n") }
}

pub fn list(result: &Value) -> String {
    let rows = items(get(result, "items"))
        .iter()
        .map(|item| {
            format!("{}\t{}\t{}\t{}", text(item, "id"), text(item, "number"), text(item, "status"), text(item, "title"))
        })
        .collect();
    format!("{}\nTotal: {}{}", rows_or(rows, "No items."), text(result, "total"), more(result))
}

pub fn queue(queue: &Value) -> String {
    let lines = items(get(queue, "buckets"))
        .iter()
        .flat_map(|bucket| items(get(bucket, "rows")))
        .map(|row| {
            let late = if truthy(get(row, "late")) { " late" } else { "" };
            format!(
                "{}\t{}\t{}\t{}{late}\t{}",
                text(row, "id"),
                text(row, "number"),
                text(row, "status"),
                or(get(row, "due"), "-"),
                text(row, "title")
            )
        })
        .collect();
    format!(
        "{}\nTotal: {} · Page {}/{}",
        rows_or(lines, "No open tickets."),
        text(queue, "total"),
        text(queue, "page"),
        text(queue, "pageCount")
    )
}

/// `text.replace(/^/gm, indent)`: the indent at the start and after every line terminator.
fn indent_lines(text: &str, indent: &str) -> String {
    let mut out = String::with_capacity(text.len() + indent.len());
    out.push_str(indent);
    for ch in text.chars() {
        out.push(ch);
        if matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
            out.push_str(indent);
        }
    }
    out
}

pub fn comments(comments: &Value) -> String {
    comments_at(items(Some(comments)), 0)
}

fn comments_at(comments: &[Value], depth: usize) -> String {
    let indent = "  ".repeat(depth);
    comments
        .iter()
        .map(|comment| {
            let files: String = items(get(comment, "files"))
                .iter()
                .map(|file| format!("\n{indent}  [file] {}: {}", text(file, "name"), text(file, "url")))
                .collect();
            let head = format!(
                "{indent}#{} {} · {}",
                text(comment, "id"),
                text(comment, "author"),
                text(comment, "createdTime")
            );
            let body = indent_lines(&text(comment, "text"), &format!("{indent}  "));
            let replies = items(get(comment, "replies"));
            let replies = if replies.is_empty() { String::new() } else { format!("\n{}", comments_at(replies, depth + 1)) };
            format!("{head}\n{body}{files}{replies}")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn images(images: &Value) -> String {
    let rows = items(Some(images)).iter().map(|image| format!("{}\t{}", text(image, "path"), text(image, "name"))).collect();
    rows_or(rows, "No images.")
}

pub fn users(users: &Value) -> String {
    items(Some(users))
        .iter()
        .map(|user| format!("{}\t{}", text(user, "id"), text(user, "name")))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn timesheet_save(verb: &str, result: &Value) -> String {
    let dates = match get(result, "taskDates") {
        Some(dates) if truthy(Some(dates)) => {
            format!("\nTask dates: {} → {}", text(dates, "start"), text(dates, "end"))
        }
        _ => String::new(),
    };
    format!("{verb} timesheet {}.{dates}", text(result, "id"))
}

pub fn timesheets(list: &Value) -> String {
    let rows = items(get(list, "entries"))
        .iter()
        .map(|entry| {
            format!(
                "{}\t{}\t{}h\t{} {}\t{}\t{}",
                text(entry, "id"),
                text(entry, "date"),
                text(entry, "hours"),
                text(entry, "recordKind"),
                text(entry, "recordId"),
                text(entry, "recordLabel"),
                text(entry, "projectLabel")
            )
        })
        .collect();
    format!(
        "{}\nTotal {} → {}: {}h",
        rows_or(rows, "No timesheets."),
        text(list, "from"),
        text(list, "to"),
        text(list, "totalHours")
    )
}

pub fn create_task(result: &Value) -> String {
    match get(result, "needs") {
        Some(Value::Null) => format!("Created task {}.", text(result, "taskId")),
        _ => {
            let values: Vec<String> = items(get(result, "options")).iter().map(|option| text(option, "value")).collect();
            format!("Pass --type with one of: {}", values.join(", "))
        }
    }
}

pub fn fields(fields: &Value) -> String {
    items(Some(fields))
        .iter()
        .map(|field| {
            let flags = [
                text(field, "type"),
                if truthy(get(field, "required")) { "required".into() } else { String::new() },
                if truthy(get(field, "readonly")) { "readonly".into() } else { String::new() },
            ];
            let flags: Vec<String> = flags.into_iter().filter(|flag| !flag.is_empty()).collect();
            let head = format!("{}\t{}\t{}", text(field, "name"), text(field, "label"), flags.join(", "));
            let options: String = items(get(field, "options"))
                .iter()
                .map(|option| format!("\n  {}\t{}", text(option, "value"), text(option, "label")))
                .collect();
            head + &options
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn projects(result: &Value) -> String {
    let rows = items(get(result, "projects"))
        .iter()
        .map(|p| format!("{}\t{}\t{}", text(p, "id"), text(p, "status"), text(p, "name")))
        .collect();
    format!("{}{}", rows_or(rows, "No projects."), more(result))
}

/// `zerux pms status`: one line for the account state.
pub fn account_status(status: &Value) -> String {
    match status.get("state").and_then(Value::as_str) {
        Some("connected") => format!(
            "Connected to {} as {} (user {}).",
            text(status, "baseUrl"),
            text(status, "userName"),
            text(status, "userId")
        ),
        Some("not-configured") => {
            let mut line = String::from(NOT_CONNECTED);
            if truthy(get(status, "skillConfigFound")) {
                line.push_str("\nA /pms skill config was found: connect from it in Zerux Settings → Integrations.");
            }
            line
        }
        _ => text(status, "message"),
    }
}

pub const NOT_CONNECTED: &str = "PMS is not connected. Connect it in Settings → Integrations.";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_item_detail() {
        let item = json!({
            "kind": "ticket", "id": "1596498", "number": "TT-1201", "title": "Không gửi được ZNS",
            "url": "https://pms.example.vn/index.php?module=HelpDesk&record=1596498",
            "status": "Open", "priority": "", "category": "Bug", "projectLabel": null, "hours": 1.5,
            "createdTime": "2026-12-01 09:00:00",
            "sections": [{ "key": "description", "text": "Line 1\nLine 2" }],
            "ticket": { "images": [{ "name": "a.png", "url": "https://pms/a.png" }] },
            "nextStatuses": [{ "value": "In Progress", "label": "In Progress" }, { "value": "Closed", "label": "Closed" }]
        });
        assert_eq!(
            detail(&item),
            "Ticket TT-1201: Không gửi được ZNS\n\
             URL: https://pms.example.vn/index.php?module=HelpDesk&record=1596498\n\
             Status: Open · Priority: - · Category: Bug\n\
             Project: - · Logged: 1.5h · Created: 2026-12-01 09:00:00\n\
             \n\
             ## description\n\
             Line 1\nLine 2\n\
             \n\
             ## images (zerux pms images 1596498 downloads them)\n\
             - a.png: https://pms/a.png\n\
             \n\
             Next statuses: In Progress, Closed"
        );
        let task = json!({
            "kind": "task", "id": "28073", "number": "", "title": "Fix", "url": "u", "status": "Open",
            "priority": "high", "category": "", "projectLabel": "CRM", "hours": 2.0, "createdTime": "t",
            "sections": [], "ticket": null, "nextStatuses": []
        });
        assert_eq!(
            detail(&task),
            "Task 28073: Fix\nURL: u\nStatus: Open · Priority: high · Category: -\nProject: CRM · Logged: 2h · Created: t"
        );
    }

    #[test]
    fn formats_lists_and_queue() {
        let result = json!({
            "items": [{ "id": "1", "number": "TT-1", "status": "Open", "title": "A" }],
            "total": 41, "nextOffset": 20
        });
        assert_eq!(list(&result), "1\tTT-1\tOpen\tA\nTotal: 41\n… more with --offset 20");
        assert_eq!(list(&json!({ "items": [], "total": 0, "nextOffset": null })), "No items.\nTotal: 0");

        let q = json!({
            "buckets": [
                { "rows": [{ "id": "9", "number": "TT-9", "status": "Open", "due": "2026-12-21", "late": true, "title": "Late one" }] },
                { "rows": [{ "id": "8", "number": "TT-8", "status": "Wait", "due": "", "late": false, "title": "No due" }] }
            ],
            "total": 2, "page": 1, "pageCount": 1
        });
        assert_eq!(
            queue(&q),
            "9\tTT-9\tOpen\t2026-12-21 late\tLate one\n8\tTT-8\tWait\t-\tNo due\nTotal: 2 · Page 1/1"
        );
        assert_eq!(
            queue(&json!({ "buckets": [], "total": 0, "page": 1, "pageCount": 0 })),
            "No open tickets.\nTotal: 0 · Page 1/0"
        );

        let p = json!({ "projects": [{ "id": "5", "status": "Active", "name": "Đà Thử" }], "nextOffset": null });
        assert_eq!(projects(&p), "5\tActive\tĐà Thử");
        assert_eq!(projects(&json!({ "projects": [], "nextOffset": 50 })), "No projects.\n… more with --offset 50");
    }

    #[test]
    fn formats_nested_comments() {
        let list = json!([
            {
                "id": "11", "author": "An", "createdTime": "2026-12-01 10:00", "text": "Hello\r\nworld",
                "files": [{ "name": "log.txt", "url": "https://pms/log.txt" }],
                "replies": [{ "id": "12", "author": "Bình", "createdTime": "2026-12-01 11:00", "text": "Ok\nthanks", "files": [], "replies": [] }]
            },
            { "id": "13", "author": "Chi", "createdTime": "t", "text": "", "files": [], "replies": [] }
        ]);
        assert_eq!(
            comments(&list),
            "#11 An · 2026-12-01 10:00\n  Hello\r  \n  world\n  [file] log.txt: https://pms/log.txt\n  #12 Bình · 2026-12-01 11:00\n    Ok\n    thanks\n\n#13 Chi · t\n  "
        );
        assert_eq!(comments(&json!([])), "");
    }

    #[test]
    fn formats_timesheets_fields_and_small_results() {
        let list = json!({
            "from": "2026-12-14", "to": "2026-12-20", "totalHours": 7.5,
            "entries": [{ "id": "7", "date": "2026-12-14", "hours": 7.5, "recordId": "28073", "recordKind": "task",
                          "recordLabel": "Fix", "projectLabel": "CRM", "description": "d" }]
        });
        assert_eq!(timesheets(&list), "7\t2026-12-14\t7.5h\ttask 28073\tFix\tCRM\nTotal 2026-12-14 → 2026-12-20: 7.5h");
        assert_eq!(
            timesheets(&json!({ "from": "a", "to": "b", "totalHours": 0, "entries": [] })),
            "No timesheets.\nTotal a → b: 0h"
        );
        assert_eq!(
            timesheet_save("Logged", &json!({ "id": "7", "taskDates": { "start": "2026-12-01", "end": "2026-12-14" } })),
            "Logged timesheet 7.\nTask dates: 2026-12-01 → 2026-12-14"
        );
        assert_eq!(timesheet_save("Deleted", &json!({ "id": "7", "taskDates": null })), "Deleted timesheet 7.");
        assert_eq!(create_task(&json!({ "needs": null, "taskId": "99" })), "Created task 99.");
        assert_eq!(
            create_task(&json!({ "needs": "taskType", "options": [{ "value": "Dev" }, { "value": "Test" }] })),
            "Pass --type with one of: Dev, Test"
        );
        let f = json!([
            { "name": "ticketstatus", "label": "Status", "type": "picklist", "required": true, "readonly": false,
              "options": [{ "value": "Open", "label": "Mở" }] },
            { "name": "createdtime", "label": "Created", "type": "datetime", "required": false, "readonly": true, "options": [] }
        ]);
        assert_eq!(
            fields(&f),
            "ticketstatus\tStatus\tpicklist, required\n  Open\tMở\ncreatedtime\tCreated\tdatetime, readonly"
        );
        assert_eq!(images(&json!([{ "path": "/tmp/a.png", "name": "a.png" }])), "/tmp/a.png\ta.png");
        assert_eq!(images(&json!([])), "No images.");
        assert_eq!(users(&json!([{ "id": "1", "name": "An" }, { "id": "2", "name": "Bình" }])), "1\tAn\n2\tBình");
    }

    #[test]
    fn pretty_json_matches_json_stringify() {
        let value = json!({ "b": 2.0, "a": [1, 1.25, null], "s": "x\u{1}y", "e": {}, "l": [] });
        assert_eq!(
            pretty_json(&value),
            "{\n  \"b\": 2,\n  \"a\": [\n    1,\n    1.25,\n    null\n  ],\n  \"s\": \"x\\u0001y\",\n  \"e\": {},\n  \"l\": []\n}"
        );
    }

    #[test]
    fn formats_account_status() {
        assert_eq!(account_status(&json!({ "state": "not-configured", "skillConfigFound": false })), NOT_CONNECTED);
        assert_eq!(
            account_status(&json!({ "state": "connected", "baseUrl": "https://pms.example.vn", "username": "an",
                                     "userId": "19x5", "userName": "An" })),
            "Connected to https://pms.example.vn as An (user 19x5)."
        );
    }
}
