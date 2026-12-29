//! CPTimeSheets: log, list, edit, delete, and the task dates that follow them (`pms-timesheets.ts`).

use serde_json::{Map, Value, json};

use crate::args::{self, Res};
use crate::client::PmsClient;
use crate::core::Pms;
use crate::js::{self, Record};
use crate::records::{date_span, field, record, saved_record_id, span_value, strip_ws_prefix};

// OpenAPI `list` refuses more rows per page.
const LIST_PAGE_SIZE: usize = 100;

fn hours_arg(value: Option<&Value>, path: &str) -> Res<i64> {
    let hours = args::int(value, path, 0)?;
    if hours > 8 {
        return Err(args::invalid(path, "too big: expected number to be <=8"));
    }
    Ok(hours)
}

fn minutes_arg(value: Option<&Value>, path: &str) -> Res<i64> {
    let minutes = args::int(value, path, i64::MIN)?;
    if ![0, 15, 30, 45].contains(&minutes) {
        return Err("Minutes must be 0, 15, 30 or 45.".into());
    }
    Ok(minutes)
}

fn record_kind(row: &Record) -> &'static str {
    if !field(row, "related_toticket_title_id").is_empty() {
        return "ticket";
    }
    if field(row, "related_toprojecttaskstatus_id").is_empty() { "other" } else { "task" }
}

struct Timesheet {
    json: Value,
    date: String,
    hours: f64,
}

fn to_timesheet(row: &Record) -> Timesheet {
    let hours = js::num_or_zero(Some(&Value::String(field(row, "total_hours"))));
    let date = field(row, "apply_date");
    Timesheet {
        json: json!({
            "id": strip_ws_prefix(&field(row, "id")),
            "date": date,
            "hours": js::num(hours),
            "recordId": field(row, "related_to"),
            "recordKind": record_kind(row),
            "recordLabel": field(row, "related_to_label"),
            "projectLabel": field(row, "related_project_label"),
            "description": field(row, "description"),
        }),
        date,
        hours,
    }
}

pub async fn list_all(pms: &PmsClient, module: &str, filters: &Value) -> Res<Vec<Record>> {
    let mut rows = Vec::new();
    let mut offset = 0;
    loop {
        let payload = pms
            .open_api(
                "list",
                &[
                    ("module", module.into()),
                    ("filters", filters.to_string()),
                    ("offset", offset.to_string()),
                    ("max_rows", LIST_PAGE_SIZE.to_string()),
                    ("sort_column", "createdtime".into()),
                    ("sort_order", "ASC".into()),
                ],
                None,
            )
            .await?;
        let page = js::array(payload.get("entry_list"));
        rows.extend(page.iter().map(|row| record(Some(row)).clone()));
        if page.len() < LIST_PAGE_SIZE {
            return Ok(rows);
        }
        offset += LIST_PAGE_SIZE;
    }
}

async fn retrieve_timesheet(pms: &PmsClient, id: &str) -> Res<Record> {
    let payload = pms
        .open_api("retrieve", &[("module", "CPTimeSheets".into()), ("record", id.into())], None)
        .await?;
    let rec = record(js::present(payload.get("data"))).clone();
    if field(&rec, "related_to").is_empty() {
        return Err(format!("PMS timesheet {id} was not found or you cannot view it."));
    }
    Ok(rec)
}

/// Sets a task's actual and plan dates to the first and last day of its timesheets. OpenAPI
/// matches the record label (not unique), so rows are matched on the id here.
async fn sync_task_dates(pms: &PmsClient, record_id: &str, record_label: &str) -> Res<Value> {
    let rows: Vec<Record> = list_all(
        pms,
        "CPTimeSheets",
        &json!([{ "name": "related_to", "value": record_label, "operator": "e" }]),
    )
    .await?
    .into_iter()
    .filter(|row| field(row, "related_to") == record_id)
    .collect();
    let span = date_span(&rows.iter().map(|row| field(row, "apply_date")).collect::<Vec<_>>());
    let Some((start, end)) = span.clone().filter(|_| rows.iter().any(|row| record_kind(row) == "task")) else {
        return Ok(Value::Null);
    };
    let task = pms
        .open_api("retrieve", &[("module", "ProjectTask".into()), ("record", record_id.into())], None)
        .await?;
    let task = record(task.get("data"));
    let dates: Map<String, Value> = [
        ("startdate", &start),
        ("enddate", &end),
        ("start_date_plan", &start),
        ("end_date_plan", &end),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), json!(v)))
    .collect();
    if dates.iter().any(|(k, v)| field(task, k) != v.as_str().unwrap_or_default()) {
        let mut data = dates;
        data.insert("record".into(), json!(record_id));
        pms.open_api(
            "update",
            &[("module", "ProjectTask".into())],
            Some(json!({ "module": "ProjectTask", "record": record_id, "data": data })),
        )
        .await?;
    }
    Ok(span_value(span))
}

impl Pms {
    pub async fn log_time(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let kind = args::one_of(map.get("kind"), "kind", &["ticket", "task"])?;
        let id = args::id(map.get("id"), "id")?;
        let hours = hours_arg(map.get("hours"), "hours")?;
        let minutes = minutes_arg(map.get("minutes"), "minutes")?;
        let category = args::string(map.get("category"), "category", 1, 100)?;
        let date = args::date(map.get("date"), "date")?;
        let description = args::string(map.get("description"), "description", 0, 5000)?;
        let overtime = args::optional(map.get("overtime"), |v| args::boolean(v, "overtime"))?.unwrap_or(false);
        if hours * 60 + minutes <= 0 {
            return Err("Log at least one minute.".into());
        }
        let pms = self.connected_client().await?;
        let item = self.get_item(&kind, &id).await?;
        let title = item["title"].as_str().unwrap_or_default().to_string();
        let description = js::trim(&description);
        let mut data = json!({
            "related_to": id,
            "apply_date": date,
            "cptimesheets_hours": hours.to_string(),
            "cptimesheets_minutes": minutes.to_string(),
            "cptimesheets_task": category,
            "name": format!("Log {date}"),
            "description": if description.is_empty() { title.clone() } else { description.to_string() },
            "assigned_user_id": format!("Users:{}", pms.user_id()),
        });
        if overtime {
            data["is_overtime"] = json!("1");
        }
        // PMS only derives the project in its web form; reports group timesheets by it.
        if let Some(project) = item["projectId"].as_str().filter(|p| !p.is_empty()) {
            data["related_project"] = json!(project);
        }
        let created = pms
            .open_api(
                "create",
                &[("module", "CPTimeSheets".into())],
                Some(json!({ "module": "CPTimeSheets", "data": data })),
            )
            .await?;
        let task_dates = if kind == "task" { sync_task_dates(&pms, &id, &title).await? } else { Value::Null };
        Ok(json!({ "id": saved_record_id(&created), "taskDates": task_dates }))
    }

    pub async fn logged_hours(&self, input: Option<&Value>) -> Res<Value> {
        let day = args::date(input, "")?;
        let pms = self.connected_client().await?;
        let data = pms
            .cloud_work(json!({
                "RequestAction": "getTotalTime",
                "Params": { "filters": [
                    { "name": "apply_date", "value": format!("{day},{day}"), "operator": "between" },
                    { "name": "main_owner_id", "value": pms.user_id(), "operator": "e" },
                ]},
            }))
            .await?;
        Ok(js::num(js::num_or_zero(Some(&Value::String(field(&data, "total"))))))
    }

    /// Timesheets between two days, oldest first; mine unless another owner (or `all`) is asked.
    pub async fn timesheets(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let from = args::date(map.get("from"), "from")?;
        let to = args::date(map.get("to"), "to")?;
        let owner_id = args::optional(map.get("ownerId"), |v| args::id_or_all(v, "ownerId"))?;
        if js::utf16_cmp(&from, &to).is_gt() {
            return Err("--from must not be after --to.".into());
        }
        let pms = self.connected_client().await?;
        let owner = owner_id.unwrap_or_else(|| pms.user_id());
        let mut filters = vec![json!({ "name": "apply_date", "value": format!("{from},{to}"), "operator": "bw" })];
        if owner != "all" {
            filters.push(json!({ "name": "main_owner_id", "value": owner, "operator": "e" }));
        }
        let mut entries: Vec<Timesheet> =
            list_all(&pms, "CPTimeSheets", &Value::Array(filters)).await?.iter().map(to_timesheet).collect();
        entries.sort_by(|a, b| crate::collate::locale_compare(&a.date, &b.date));
        let total = entries.iter().fold(0.0, |sum, e| sum + e.hours);
        Ok(json!({
            "from": from,
            "to": to,
            "totalHours": js::num(js::round2(total)),
            "entries": entries.into_iter().map(|e| e.json).collect::<Vec<_>>(),
        }))
    }

    pub async fn update_timesheet(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let id = args::id(map.get("id"), "id")?;
        let hours = args::optional(map.get("hours"), |v| hours_arg(v, "hours"))?;
        let minutes = args::optional(map.get("minutes"), |v| minutes_arg(v, "minutes"))?;
        let category = args::optional(map.get("category"), |v| args::string(v, "category", 1, 100))?;
        let date = args::optional(map.get("date"), |v| args::date(v, "date"))?;
        let description = args::optional(map.get("description"), |v| args::string(v, "description", 0, 5000))?;
        let overtime = args::optional(map.get("overtime"), |v| args::boolean(v, "overtime"))?;
        let pms = self.connected_client().await?;
        let rec = retrieve_timesheet(&pms, &id).await?;
        let changes = [
            ("cptimesheets_hours", hours.map(|h| h.to_string())),
            ("cptimesheets_minutes", minutes.map(|m| m.to_string())),
            ("cptimesheets_task", category),
            ("apply_date", date),
            ("description", description),
            ("is_overtime", overtime.map(|o| u8::from(o).to_string())),
        ];
        let mut data: Map<String, Value> =
            changes.into_iter().filter_map(|(k, v)| v.map(|v| (k.to_string(), json!(v)))).collect();
        if data.is_empty() {
            return Err("Nothing to change: pass hours, minutes, category, date, description or overtime.".into());
        }
        let current = |key: &str| {
            let text = data.get(key).and_then(Value::as_str).map_or_else(|| field(&rec, key), str::to_string);
            js::num_or_zero(Some(&Value::String(text)))
        };
        if current("cptimesheets_hours") * 60.0 + current("cptimesheets_minutes") <= 0.0 {
            return Err("A timesheet needs at least one minute; delete it instead.".into());
        }
        data.insert("record".into(), json!(id));
        pms.open_api(
            "update",
            &[("module", "CPTimeSheets".into())],
            Some(json!({ "module": "CPTimeSheets", "record": id, "data": data })),
        )
        .await?;
        let task_dates =
            sync_task_dates(&pms, &field(&rec, "related_to"), &field(&rec, "related_to_label")).await?;
        Ok(json!({ "id": id, "taskDates": task_dates }))
    }

    pub async fn delete_timesheet(&self, input: Option<&Value>) -> Res<Value> {
        let id = args::id(input, "")?;
        let pms = self.connected_client().await?;
        let rec = retrieve_timesheet(&pms, &id).await?;
        pms.open_api(
            "delete",
            &[("module", "CPTimeSheets".into())],
            Some(json!({ "module": "CPTimeSheets", "record": id })),
        )
        .await?;
        let task_dates =
            sync_task_dates(&pms, &field(&rec, "related_to"), &field(&rec, "related_to_label")).await?;
        Ok(json!({ "id": id, "taskDates": task_dates }))
    }
}
