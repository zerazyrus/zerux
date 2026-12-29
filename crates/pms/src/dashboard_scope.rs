//! Ticket Dashboard filters, actions and scope (`pms-dashboard-scope.ts`), plus the queue and the
//! user list (`pms-queue.ts`).

use serde_json::{Map, Value, json};

use crate::args::{self, Res};
use crate::client::PmsClient;
use crate::collate::locale_compare;
use crate::core::Pms;
use crate::js;
use crate::records::{field, field_in, record};
use crate::ticket_rules;

pub const QUEUE_ROLES: [&str; 4] = ["processing", "verification", "analysis", "reception"];
pub const PAGE_SIZES: [f64; 5] = [5.0, 10.0, 20.0, 50.0, 100.0];
pub const DEFAULT_PAGE_SIZE: f64 = 20.0;
pub const NO_PROJECT: &str = "__none__";
pub const METRICS: [&str; 9] =
    ["all", "late", "soon", "sla_over", "sla_soon", "stale", "missing", "waitcus", "parked"];
pub const PERIODS: [&str; 4] = ["week", "month", "quarter", "year"];
const QUADRANTS: [&str; 4] = ["do_now", "plan", "delegate", "limit"];

#[derive(Clone, Debug)]
pub struct Filters {
    roles: Vec<String>,
    user: Option<String>,
    companies: Vec<String>,
    project_types: Vec<String>,
    projects: Vec<String>,
    departments: Vec<String>,
}

fn strings(value: Option<&Value>, path: &str, max_len: usize) -> Res<Vec<String>> {
    args::list(value, path, 200, |v, p| args::string(v, p, 0, max_len))
}

/// `DashboardFiltersSchema`.
pub fn filters_arg(value: Option<&Value>, path: &str) -> Res<Filters> {
    let map = match value {
        Some(Value::Object(map)) => map,
        other => {
            return Err(args::invalid(path, format!("expected object, received {}", kind_name(other))));
        }
    };
    let at = |key: &str| args::join(path, key);
    Ok(Filters {
        roles: args::list(map.get("roles"), &at("roles"), QUEUE_ROLES.len(), |v, p| {
            args::one_of(v, p, &QUEUE_ROLES)
        })?,
        user: args::optional(map.get("user"), |v| args::id_or_empty(v, &at("user")))?,
        companies: strings(map.get("companies"), &at("companies"), 300)?,
        project_types: strings(map.get("projectTypes"), &at("projectTypes"), 100)?,
        projects: strings(map.get("projects"), &at("projects"), 300)?,
        departments: strings(map.get("departments"), &at("departments"), 300)?,
    })
}

fn kind_name(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Array(_)) => "array",
        Some(_) => "other",
    }
}

/// `filters`, `period` and `picked` of every report view.
pub fn report_args(input: Option<&Value>) -> Res<(Filters, String, String)> {
    let map = args::object(input)?;
    Ok((
        filters_arg(map.get("filters"), "filters")?,
        args::one_of(map.get("period"), "period", &PERIODS)?,
        args::string(map.get("picked"), "picked", 0, 20)?,
    ))
}

/// The `filters` object of the Ticket Dashboard actions; PMS takes every filter as a list.
fn request_filters(filters: &Filters) -> Value {
    let mut out = json!({
        "roles": filters.roles,
        "company": filters.companies,
        "project_types": filters.project_types,
        "project": filters.projects,
        "department": filters.departments,
    });
    if let Some(user) = &filters.user {
        out["user"] = json!(user);
    }
    out
}

/// One `HelpDesk/TicketDashboard` action under the filters; `extra` adds sections or drill params.
pub async fn dashboard_action(pms: &PmsClient, mode: &str, filters: &Filters, extra: Value) -> Res<Value> {
    let mut params = Map::new();
    params.insert("filters".into(), request_filters(filters));
    if let Value::Object(extra) = extra {
        params.extend(extra);
    }
    pms.web_action(vec![
        ("module".into(), "HelpDesk".into()),
        ("action".into(), "TicketDashboard".into()),
        ("mode".into(), mode.into()),
        ("params".into(), Value::Object(params).to_string()),
    ])
    .await
}

/// A PMS list, which PHP sends as an object when its keys are not 0..n.
pub fn strings_of(value: Option<&Value>) -> Vec<String> {
    let list: Vec<&Value> = match value {
        Some(Value::Array(items)) => items.iter().collect(),
        Some(Value::Object(_)) => js::values(value),
        _ => Vec::new(),
    };
    list.into_iter().map(|v| js::to_js_string(Some(v))).collect()
}

impl Pms {
    /// The kept filter values and the choices `getData` returns next to every full load.
    pub async fn dashboard_scope(&self, result: &Value) -> Value {
        let filters = record(js::get(Some(result), "filters"));
        let kept = record(filters.get("values"));
        let options = record(filters.get("options"));
        let type_labels = self.picklist_or_empty("HelpDesk", "helpdesk_project_type").await;
        let project_types: Vec<Value> = strings_of(options.get("project_types"))
            .into_iter()
            .map(|value| {
                type_labels
                    .iter()
                    .find(|o| o["value"] == value.as_str())
                    .cloned()
                    .unwrap_or_else(|| json!({ "value": value, "label": value, "color": null }))
            })
            .collect();
        json!({
            "kept": {
                "companies": strings_of(kept.get("company")),
                "projectTypes": strings_of(kept.get("project_types")),
                "projects": strings_of(kept.get("project")),
                "departments": strings_of(kept.get("department")),
            },
            "companies": strings_of(options.get("companies")),
            "projectTypes": project_types,
            "projects": strings_of(options.get("projects")),
            "departments": strings_of(options.get("departments")),
        })
    }

    /// The Ticket Dashboard `detail` section, the queue PMS users work from every day.
    pub async fn queue(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let filters = filters_arg(map.get("filters"), "filters")?;
        let layout = args::one_of(map.get("layout"), "layout", &["eisenhower", "list", "project"])?;
        let keyword = args::string(map.get("keyword"), "keyword", 0, 200)?;
        let status = args::string(map.get("status"), "status", 0, 100)?;
        let page = args::int(map.get("page"), "page", 1)?;
        let quadrant_pages = match map.get("quadrantPages") {
            Some(Value::Object(pages)) => {
                let mut out = Map::new();
                for key in js::keys(pages) {
                    let path = format!("quadrantPages.{key}");
                    args::one_of(Some(&json!(key)), &path, &QUADRANTS)?;
                    out.insert(key.clone(), json!(args::int(pages.get(key), &path, 1)?));
                }
                out
            }
            _ => return Err(args::invalid("quadrantPages", "expected record")),
        };
        let page_size = args::number(map.get("pageSize"), "pageSize")?;
        if !PAGE_SIZES.contains(&page_size) {
            return Err(args::invalid("pageSize", "Invalid input"));
        }
        let drill = args::optional(map.get("drill"), drill_arg)?;
        let pms = self.connected_client().await?;
        let mut detail = json!({
            "layout": layout,
            "keyword": keyword,
            "status": status,
            "page": page,
            "quadrant_pages": quadrant_pages,
            "page_size": js::num(page_size),
        });
        if let Some(drill) = drill {
            detail["drill"] = drill;
        }
        let result =
            dashboard_action(&pms, "getData", &filters, json!({ "sections": ["detail"], "detail": detail }))
                .await?;
        let detail = js::present(js::get(Some(&result), "detail"));
        let people = js::present(js::get(detail, "people"));
        let total = js::num_or_zero(js::get(detail, "total"));
        let page_size_applied = {
            let n = js::num_or_zero(js::get(detail, "page_size"));
            if n == 0.0 { DEFAULT_PAGE_SIZE } else { n }
        };
        let quadrants = js::present(js::get(detail, "quadrants"));
        let empty = json!({});
        let buckets: Vec<Value> = match layout.as_str() {
            "eisenhower" => QUADRANTS
                .iter()
                .map(|key| {
                    let raw = js::present(js::get(quadrants, key)).unwrap_or(&empty);
                    bucket(key, raw, people)
                })
                .collect(),
            "project" => js::array(js::get(detail, "groups"))
                .iter()
                .map(|group| bucket(&field_in(Some(group), "key"), group, people))
                .collect(),
            _ => {
                let raw = json!({ "rows": js::get(detail, "rows").cloned(), "total": js::num(total) });
                vec![bucket("all", &raw, people)]
            }
        };
        let current_page = js::num_or_zero(js::get(detail, "page"));
        Ok(json!({
            "layout": layout,
            "scope": self.dashboard_scope(&result).await,
            "statuses": js::array(js::get(detail, "statuses")).iter().map(|v| js::to_js_string(Some(v))).collect::<Vec<_>>(),
            "total": js::num(total),
            "buckets": buckets,
            "page": if current_page == 0.0 { json!(1) } else { js::num(current_page) },
            "pageCount": js::num((total / page_size_applied).ceil().max(1.0)),
            "pageSize": js::num(page_size_applied),
        }))
    }

    /// Everyone the missing-field form can name as Người xác minh / xử lý.
    pub async fn users(&self) -> Res<Vec<Value>> {
        let pms = self.connected_client().await?;
        // getListUser rejects max_rows above 100 (with success "0", not an HTTP error).
        let page_size = 100;
        let mut users: Vec<Value> = Vec::new();
        let mut offset = 0;
        loop {
            let data = pms
                .cloud_work(json!({
                    "RequestAction": "getListUser",
                    "Params": { "paging": { "offset": offset, "max_rows": page_size } },
                }))
                .await?;
            if js::to_js_string(data.get("success")) == "0" {
                let message = js::to_js_string(Some(js::present(data.get("message")).unwrap_or(&json!("failed"))));
                return Err(format!("PMS getListUser: {message}"));
            }
            let list = data.get("entry_list");
            let page: Vec<Value> = if js::truthy(list) && js::is_object_like(list) {
                js::values(list).into_iter().cloned().collect()
            } else {
                Vec::new()
            };
            let count = page.len();
            users.extend(page);
            if count < page_size {
                break;
            }
            offset += page_size;
        }
        let mut out: Vec<Value> = users
            .iter()
            .map(|user| {
                let rec = record(Some(user));
                let full = field(rec, "full_name");
                let joined = format!("{} {}", field(rec, "first_name"), field(rec, "last_name"));
                let joined = js::trim(&joined);
                let name = if !full.is_empty() {
                    full
                } else if !joined.is_empty() {
                    joined.to_string()
                } else {
                    field(rec, "user_name")
                };
                json!({ "id": field(rec, "id"), "name": name })
            })
            .filter(|user| user["id"] != "")
            .collect();
        out.sort_by(|a, b| {
            locale_compare(a["name"].as_str().unwrap_or(""), b["name"].as_str().unwrap_or(""))
        });
        Ok(out)
    }

    pub async fn ticket_field_options(&self, input: Option<&Value>) -> Res<Value> {
        let name = args::string(input, "", 0, usize::MAX)?;
        if ticket_rules::rule_kind(&name) != Some("picklist") {
            return Err(format!("{name} is not a ticket picklist field."));
        }
        Ok(Value::Array(self.picklist("HelpDesk", &name).await?))
    }
}

/// The optional `drill` of the queue: a KPI card or one cell of the employee/project table.
fn drill_arg(value: Option<&Value>) -> Res<Value> {
    let map = match value {
        Some(Value::Object(map)) => map,
        _ => return Err(args::invalid("drill", "expected object")),
    };
    let metrics_or_empty: Vec<&str> = std::iter::once("").chain(METRICS).collect();
    match map.get("type").and_then(Value::as_str) {
        Some("k") => Ok(json!({ "type": "k", "value": args::one_of(map.get("value"), "drill.value", &METRICS)? })),
        Some("g") => {
            let mut out = json!({
                "type": "g",
                "kind": args::one_of(map.get("kind"), "drill.kind", &["user", "project"])?,
                "value": args::string(map.get("value"), "drill.value", 0, 300)?,
                "metric": args::one_of(map.get("metric"), "drill.metric", &metrics_or_empty)?,
            });
            if let Some(project) =
                args::optional(map.get("project"), |v| args::string(v, "drill.project", 0, 300))?
            {
                out["project"] = json!(project);
            }
            if let Some(exclude) = args::optional(map.get("exclude"), |v| {
                args::list(v, "drill.exclude", 50, |v, p| args::string(v, p, 0, 300))
            })? {
                out["exclude"] = json!(exclude);
            }
            Ok(out)
        }
        _ => Err(args::invalid("drill.type", "Invalid input")),
    }
}

fn person_name(people: Option<&Value>, id: &str) -> String {
    match js::get(people, id) {
        Some(person @ Value::Object(_)) => field_in(Some(person), "name"),
        Some(person @ Value::Array(_)) => field_in(Some(person), "name"),
        _ => String::new(),
    }
}

fn queue_row(row: &Value, people: Option<&Value>) -> Value {
    let rec = record(Some(row));
    let f = |key: &str| field(rec, key);
    let strings = |key: &str| -> Vec<String> {
        js::array(rec.get(key)).iter().map(|v| js::to_js_string(Some(v))).collect()
    };
    let flag = |key: &str| rec.get(key) == Some(&Value::Bool(true));
    let number = |key: &str| js::num(js::num_or_zero(rec.get(key)));
    json!({
        "id": f("id"),
        "number": f("no"),
        "title": f("ticket_title"),
        "status": f("ticketstatus"),
        "priority": f("ticketpriorities"),
        "category": f("ticketcategories"),
        "roles": strings("roles"),
        "missing": strings("missing"),
        "due": f("due"),
        "late": flag("late"),
        "lateDays": number("late_days"),
        "soon": flag("soon"),
        "stale": flag("stale"),
        "ageDays": number("age_days"),
        "project": f("project"),
        "important": f("importance_level") == "important",
        "receptionName": person_name(people, &f("reception_user_id")),
        "processingName": person_name(people, &f("processing_user_id")),
        "slaTotal": number("sla_total"),
        "slaLeft": number("sla_left"),
        "slaSoon": flag("sla_soon"),
        "slaOver": flag("sla_over"),
    })
}

fn bucket(key: &str, raw: &Value, people: Option<&Value>) -> Value {
    let rows = js::array(js::get(Some(raw), "rows"));
    let total = js::num_or_zero(js::get(Some(raw), "total"));
    json!({
        "key": key,
        "total": if total == 0.0 { js::num(rows.len() as f64) } else { js::num(total) },
        "late": js::num(js::num_or_zero(js::get(Some(raw), "late"))),
        "rows": rows.iter().map(|row| queue_row(row, people)).collect::<Vec<_>>(),
    })
}

/// The period frame every report view returns (`report.frame`).
pub fn report_frame(report: &Value, fallback: &str) -> Value {
    let frame = js::get(Some(report), "frame").filter(|v| v.is_object());
    let period = match js::get(frame, "period") {
        Some(Value::String(p)) if PERIODS.contains(&p.as_str()) => p.clone(),
        _ => fallback.to_string(),
    };
    json!({
        "period": period,
        "buckets": strings_of(js::get(frame, "buckets")),
        "picked": field_in(frame, "picked"),
        "previous": field_in(frame, "previous"),
        "cutoff": field_in(frame, "cutoff"),
    })
}
