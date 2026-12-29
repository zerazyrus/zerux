//! Report "SLA" (`pms-dashboard-sla.ts`).

use std::cmp::Ordering;
use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::args::{self, Res};
use crate::collate::locale_compare;
use crate::core::Pms;
use crate::dashboard::DRILL_PAGE_SIZE;
use crate::dashboard_scope::{NO_PROJECT, dashboard_action, filters_arg, report_args, report_frame};
use crate::js;
use crate::records::{field, field_of, record};

const STEPS: [&str; 3] = ["reception", "verification", "processing"];
const GROUPS: [&str; 5] = ["sla_category", "project", "reception", "verification", "processing"];
const PERSON_GROUPS: [&str; 3] = ["reception", "verification", "processing"];
const RESULTS: [&str; 6] = ["met", "over", "all_steps", "met_late", "stepped", "step_kept"];
const RESOLUTION_TYPES: [&str; 5] = ["bug", "support", "request", "other", "all"];

fn num(value: Option<&Value>) -> f64 {
    js::num_or_zero(value)
}

fn nullable_num(value: Option<&Value>) -> Value {
    match value {
        None | Some(Value::Null) => Value::Null,
        Some(Value::String(s)) if s.is_empty() => Value::Null,
        other => js::num(js::to_number(other)),
    }
}

/// Entries of a PHP map, which arrives as a list when its keys happen to be 0..n.
fn entries(value: Option<&Value>) -> Vec<(String, &Value)> {
    if js::truthy(value) && js::is_object_like(value) { js::entries(value) } else { Vec::new() }
}

fn step_counts(value: Option<&Value>) -> Value {
    let raw = record(value);
    json!({
        "reception": js::num(num(raw.get("reception"))),
        "verification": js::num(num(raw.get("verification"))),
        "processing": js::num(num(raw.get("processing"))),
    })
}

fn step_result(value: Option<&Value>) -> Value {
    if !js::truthy(value) || !js::is_object_like(value) {
        return Value::Null;
    }
    let raw = record(value);
    let late = record(raw.get("late"));
    let target = record(raw.get("target"));
    let each = |read: &dyn Fn(&str) -> Value| -> Value {
        Value::Object(STEPS.iter().map(|s| ((*s).to_string(), read(s))).collect())
    };
    json!({
        "late": each(&|step| {
            let v = late.get(step);
            json!(v == Some(&json!(true)) || v.and_then(Value::as_f64) == Some(1.0) || v == Some(&json!("1")))
        }),
        "used": step_counts(raw.get("used")),
        "target": each(&|step| nullable_num(target.get(step))),
        "past": step_counts(raw.get("past")),
    })
}

struct Row {
    key: String,
    label: String,
    total: f64,
    over: f64,
    stepped: f64,
    late: Value,
    use_median: Value,
}

/// Most past SLA first (a person tab: most late in its own step), then most tickets; the row
/// without a project or user last.
fn sort_rows(group: &str, rows: &mut [Row]) {
    let is_person = PERSON_GROUPS.contains(&group);
    let unset = |row: &Row| -> f64 {
        f64::from(u8::from(group != "sla_category" && (row.key.is_empty() || row.key == NO_PROJECT)))
    };
    let badness = |row: &Row| -> f64 {
        if is_person { row.late[group].as_f64().unwrap_or(0.0) } else { row.over }
    };
    let ord = |n: f64| n.partial_cmp(&0.0).unwrap_or(Ordering::Equal);
    rows.sort_by(|a, b| {
        let diff = unset(a) - unset(b);
        if diff != 0.0 {
            return ord(diff);
        }
        let diff = badness(b) - badness(a);
        if diff != 0.0 && !diff.is_nan() {
            return ord(diff);
        }
        let diff = b.total - a.total;
        if diff != 0.0 && !diff.is_nan() {
            return ord(diff);
        }
        locale_compare(&a.label, &b.label)
    });
}

impl Pms {
    /// Report → SLA: met and over SLA of the picked period, per step, period, breakdown and reason.
    pub async fn dashboard_sla(&self, input: Option<&Value>) -> Res<Value> {
        let (filters, period, picked) = report_args(input)?;
        let pms = self.connected_client().await?;
        let result = dashboard_action(
            &pms,
            "getData",
            &filters,
            json!({
                "sections": ["overview", "report"],
                "report": { "view": "sla", "period": period, "picked": picked },
            }),
        )
        .await?;
        let report = Value::Object(record(js::get(Some(&result), "report")).clone());
        if !js::truthy(report.get("sla")) {
            return Err("PMS could not compute the SLA report; try again in a moment.".into());
        }
        let sla = record(report.get("sla"));
        let summary = record(sla.get("summary"));
        let groups = record(sla.get("groups"));
        let labels = record(sla.get("labels"));
        let category_labels = record(labels.get("sla_category"));
        let reason_labels = record(labels.get("reason"));
        let has_people = PERSON_GROUPS
            .iter()
            .any(|g| entries(groups.get(*g)).iter().any(|(id, _)| !id.is_empty()));
        let (scope, users) = tokio::join!(self.dashboard_scope(&result), async {
            if has_people { self.users().await } else { Ok(Vec::new()) }
        });
        let names: HashMap<String, String> = users?
            .iter()
            .map(|u| (field_of(u.get("id")), field_of(u.get("name"))))
            .collect();
        let frame = report_frame(&report, &period);
        let trend = record(sla.get("trend"));
        let stages = record(sla.get("stages"));
        let over_steps = record(sla.get("over_steps"));
        let resolution = record(sla.get("resolution"));

        let row_label = |group: &str, key: &str| -> String {
            match group {
                "sla_category" => {
                    let label = field(category_labels, key);
                    if label.is_empty() { key.to_string() } else { label }
                }
                "project" => key.to_string(),
                _ if key.is_empty() => String::new(),
                _ => names.get(key).cloned().unwrap_or_else(|| key.to_string()),
            }
        };

        let mut group_map = Map::new();
        for group in GROUPS {
            let mut rows: Vec<Row> = entries(groups.get(group))
                .into_iter()
                .map(|(key, value)| {
                    let counts = record(Some(value));
                    Row {
                        label: row_label(group, &key),
                        key,
                        total: num(counts.get("total")),
                        over: num(counts.get("over")),
                        stepped: num(counts.get("stepped")),
                        late: step_counts(counts.get("late")),
                        use_median: nullable_num(counts.get("use_median")),
                    }
                })
                .collect();
            sort_rows(group, &mut rows);
            group_map.insert(
                group.into(),
                rows.into_iter()
                    .map(|row| {
                        json!({
                            "key": row.key,
                            "label": row.label,
                            "total": js::num(row.total),
                            "over": js::num(row.over),
                            "stepped": js::num(row.stepped),
                            "late": row.late,
                            "useMedian": row.use_median,
                        })
                    })
                    .collect(),
            );
        }

        let mut reasons: Vec<(String, String, f64)> = entries(sla.get("reasons"))
            .into_iter()
            .map(|(reason, count)| {
                let label = field(reason_labels, &reason);
                let label = if label.is_empty() { reason.clone() } else { label };
                (reason, label, num(Some(count)))
            })
            .collect();
        reasons.sort_by(|a, b| {
            let unset = |k: &str| i32::from(k.is_empty());
            (unset(&a.0) - unset(&b.0))
                .cmp(&0)
                .then_with(|| b.2.partial_cmp(&a.2).unwrap_or(Ordering::Equal))
        });

        let n = |r: &js::Record, k: &str| js::num(num(r.get(k)));
        Ok(json!({
            "scope": scope,
            "frame": frame,
            "summary": {
                "total": n(summary, "total"),
                "over": n(summary, "over"),
                "previousTotal": n(summary, "previous_total"),
                "previousOver": n(summary, "previous_over"),
                "stepped": n(summary, "stepped"),
                "allSteps": n(summary, "all_steps"),
                "metLate": n(summary, "met_late"),
                "overStepped": n(summary, "over_stepped"),
            },
            "trend": js::array(frame.get("buckets")).iter().map(|entry| {
                let bucket = entry.as_str().unwrap_or_default();
                let counts = record(trend.get(bucket));
                json!({
                    "bucket": bucket,
                    "total": n(counts, "total"),
                    "over": n(counts, "over"),
                    "late": step_counts(counts.get("late")),
                })
            }).collect::<Vec<_>>(),
            "groups": group_map,
            "reasons": reasons.into_iter().map(|(key, label, count)| json!({ "key": key, "label": label, "count": js::num(count) })).collect::<Vec<_>>(),
            "stages": STEPS.iter().map(|step| {
                let stage = record(stages.get(*step));
                ((*step).to_string(), json!({
                    "total": n(stage, "total"),
                    "late": n(stage, "late"),
                    "usePercent": nullable_num(stage.get("use_percent")),
                    "pastMedian": nullable_num(stage.get("past_median")),
                }))
            }).collect::<Map<_, _>>(),
            "overSteps": {
                "late": step_counts(sla.get("over_steps")),
                "none": n(over_steps, ""),
            },
            "resolution": RESOLUTION_TYPES.iter().map(|kind| {
                let row = record(resolution.get(*kind));
                json!({
                    "type": kind,
                    "total": n(row, "total"),
                    "median": nullable_num(row.get("median")),
                    "within": entries(row.get("within")).into_iter().map(|(days, count)| json!({
                        "days": js::num(js::string_to_number(&days)),
                        "count": js::num(num(Some(count))),
                    })).collect::<Vec<_>>(),
                })
            }).collect::<Vec<_>>(),
        }))
    }

    /// The tickets behind one count of the SLA view, newest completion first.
    pub async fn dashboard_sla_drill(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let source = args::one_of(map.get("source"), "source", &["sla", "completed"])?;
        let filters = filters_arg(map.get("filters"), "filters")?;
        let bucket = args::string(map.get("bucket"), "bucket", 1, 20)?;
        let key = args::string(map.get("key"), "key", 0, 300)?;
        let page = args::int(map.get("page"), "page", 1)?;
        let drill = if source == "sla" {
            let results: Vec<&str> = std::iter::once("").chain(RESULTS).collect();
            let steps: Vec<&str> = std::iter::once("").chain(STEPS).collect();
            let groups: Vec<&str> = ["", "reason"].into_iter().chain(GROUPS).collect();
            let result = args::one_of(map.get("result"), "result", &results)?;
            let step = args::one_of(map.get("step"), "step", &steps)?;
            let over_steps = args::optional(map.get("overSteps"), |v| args::one_of(v, "overSteps", &steps))?;
            let group = args::one_of(map.get("group"), "group", &groups)?;
            let mut drill = json!({ "bucket": bucket, "result": result, "step": step });
            if let Some(over_steps) = over_steps {
                drill["over_steps"] = json!(over_steps);
            }
            drill["group"] = json!(group);
            drill["key"] = json!(key);
            drill["page"] = json!(page);
            drill
        } else {
            let group = args::one_of(map.get("group"), "group", &["", "type"])?;
            json!({ "bucket": bucket, "group": group, "key": key, "page": page })
        };
        let pms = self.connected_client().await?;
        let (result, categories) = tokio::join!(
            dashboard_action(
                &pms,
                if source == "sla" { "getSlaTickets" } else { "getCompletedTickets" },
                &filters,
                json!({ "drill": drill }),
            ),
            self.picklist_or_empty("HelpDesk", "ticketcategories"),
        );
        let result = result?;
        let rows: Vec<Value> = js::array(js::get(Some(&result), "tickets"))
            .iter()
            .map(|entry| {
                let ticket = record(Some(entry));
                let category = field(ticket, "ticketcategories");
                json!({
                    "id": field(ticket, "id"),
                    "number": field(ticket, "ticket_no"),
                    "title": field(ticket, "title"),
                    "status": field(ticket, "status"),
                    "project": field(ticket, "project"),
                    "company": field(ticket, "company"),
                    "category": categories.iter().find(|o| o["value"] == category.as_str()).map_or_else(|| category.clone(), |o| field_of(o.get("label"))),
                    "completed": field(ticket, "completed"),
                    "slaCategory": field(ticket, "sla_category"),
                    "over": field(ticket, "over_sla") == "1",
                    "steps": step_result(ticket.get("steps")),
                })
            })
            .collect();
        let page_value = num(js::get(Some(&result), "page"));
        Ok(json!({
            "rows": rows,
            "total": js::num(num(js::get(Some(&result), "total"))),
            "page": if page_value == 0.0 { json!(1) } else { js::num(page_value) },
            "pageSize": DRILL_PAGE_SIZE,
        }))
    }
}
