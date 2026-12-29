//! Ticket Dashboard overview, volume report and its drilldown (`pms-dashboard.ts`).

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::args::{self, Res};
use crate::core::Pms;
use crate::dashboard_scope::{METRICS, dashboard_action, filters_arg, report_args, report_frame};
use crate::js;
use crate::records::{field_in, field_of, record};

// Drilldown page size (HelpDesk_TicketDashboardDetail_Model::PAGE_SIZE).
pub const DRILL_PAGE_SIZE: i64 = 20;
const REPORT_GROUPS: [&str; 3] = ["project", "category", "type"];
const BUG_GROUPS: [&str; 2] = ["error_origin", "error_cause"];
const TICKET_TYPES: [&str; 4] = ["bug", "support", "request", "other"];

fn counts(value: Option<&Value>) -> Value {
    let raw = record(value);
    Value::Object(
        METRICS.iter().map(|m| ((*m).to_string(), js::num(js::num_or_zero(raw.get(*m))))).collect(),
    )
}

fn label_of(options: &[Value], value: &str) -> String {
    options
        .iter()
        .find(|o| o["value"] == value)
        .map_or_else(|| value.to_string(), |o| field_of(o.get("label")))
}

/// A PMS count map; PHP sends one whose keys look like 0..n as a list.
fn count_entries(value: Option<&Value>) -> Vec<(String, f64)> {
    let owned;
    let source = match value {
        Some(v @ Value::Array(_)) => v,
        other => {
            owned = Value::Object(record(other).clone());
            &owned
        }
    };
    js::entries(Some(source)).into_iter().map(|(k, v)| (k, js::num_or_zero(Some(v)))).collect()
}

/// Report.js `prioritySeries`: most urgent picklist value at the bottom, values off the picklist after it.
fn priority_series(options: &[Value], per_bucket: &[Vec<(String, f64)>]) -> Vec<Value> {
    let mut present: Vec<String> = Vec::new();
    for counts in per_bucket {
        for (key, _) in counts {
            if !present.contains(key) {
                present.push(key.clone());
            }
        }
    }
    let known: Vec<String> = options.iter().rev().map(|o| field_of(o.get("value"))).collect();
    known
        .iter()
        .cloned()
        .chain(present.iter().filter(|v| !known.contains(v)).cloned())
        .filter(|v| present.contains(v))
        .map(|value| {
            let option = options.iter().find(|o| o["value"] == value.as_str());
            json!({
                "value": value,
                "label": option.map_or_else(|| value.clone(), |o| field_of(o.get("label"))),
                "color": option.map_or(Value::Null, |o| o["color"].clone()),
            })
        })
        .collect()
}

/// Report.js `renderCheer`: the next employee ahead by completions (competition ranks), or top 1.
fn standing_of(value: Option<&Value>, me: Option<&str>, names: &HashMap<String, String>) -> Value {
    struct Ranked {
        id: String,
        count: f64,
        rank: usize,
    }
    let mut ranked: Vec<Ranked> = Vec::new();
    for entry in js::array(value) {
        let pair = js::array(Some(entry));
        let id = js::to_js_string(pair.first());
        let count = js::num_or_zero(pair.get(1));
        let rank = match ranked.last() {
            Some(previous) if previous.count == count => previous.rank,
            _ => ranked.len() + 1,
        };
        ranked.push(Ranked { id, count, rank });
    }
    let Some(me) = me.filter(|m| !m.is_empty()) else {
        return Value::Null;
    };
    if ranked.is_empty() {
        return Value::Null;
    }
    let mine = ranked.iter().find(|r| r.id == me);
    let count = mine.map_or(0.0, |m| m.count);
    if mine.map_or(ranked.len() + 1, |m| m.rank) == 1 {
        return json!({ "top": true });
    }
    let Some(ahead) = ranked.iter().rev().find(|r| r.count > count) else {
        return Value::Null;
    };
    let third = ranked.iter().rev().find(|r| r.rank <= 3);
    json!({
        "top": false,
        "name": names.get(&ahead.id).cloned().unwrap_or_else(|| ahead.id.clone()),
        "rank": ahead.rank,
        "behind": js::num(ahead.count - count),
        "behindTop3": match third {
            Some(third) if ahead.rank > 3 => js::num(third.count - count),
            _ => Value::Null,
        },
    })
}

impl Pms {
    async fn user_names(&self, ids: &[String]) -> Res<HashMap<String, String>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        Ok(self
            .users()
            .await?
            .iter()
            .map(|u| (field_of(u.get("id")), field_of(u.get("name"))))
            .collect())
    }

    /// Ticket Dashboard "Tổng quan": KPI cards, per employee and per project.
    pub async fn dashboard_overview(&self, input: Option<&Value>) -> Res<Value> {
        let filters = filters_arg(input, "")?;
        let pms = self.connected_client().await?;
        let result =
            dashboard_action(&pms, "getData", &filters, json!({ "sections": ["overview"] })).await?;
        let overview = record(js::get(Some(&result), "overview"));
        let groups = record(overview.get("groups"));
        let group_rows = |key: &str| -> Vec<Value> {
            js::array(record(groups.get(key)).get("rows"))
                .iter()
                .map(|row| Value::Object(record(Some(row)).clone()))
                .collect()
        };
        let user_rows = group_rows("user");
        let ids: Vec<String> = user_rows.iter().map(|row| field_in(Some(row), "key")).collect();
        let (names, scope) = tokio::join!(self.user_names(&ids), self.dashboard_scope(&result));
        let names = names?;
        let by_user: Vec<Value> = user_rows
            .iter()
            .map(|row| {
                let key = field_in(Some(row), "key");
                json!({
                    "key": key,
                    "label": names.get(&key).cloned().unwrap_or_else(|| key.clone()),
                    "counts": counts(row.get("counts")),
                    "chips": js::array(row.get("chips")).iter().map(|chip| {
                        let pair = js::array(Some(chip));
                        json!({
                            "project": js::to_js_string(Some(js::present(pair.first()).unwrap_or(&json!("")))),
                            "count": js::num(js::num_or_zero(pair.get(1))),
                        })
                    }).collect::<Vec<_>>(),
                })
            })
            .collect();
        let by_project: Vec<Value> = group_rows("project")
            .iter()
            .map(|row| {
                let key = field_in(Some(row), "key");
                json!({ "key": key, "label": key, "counts": counts(row.get("counts")) })
            })
            .collect();
        Ok(json!({
            "scope": scope,
            "kpis": counts(overview.get("kpis")),
            "byUser": by_user,
            "byProject": by_project,
        }))
    }

    /// "Báo cáo" › "Tiếp nhận & hoàn thành": tickets created and completed per period.
    pub async fn dashboard_report(&self, input: Option<&Value>) -> Res<Value> {
        let (filters, period, picked) = report_args(input)?;
        let pms = self.connected_client().await?;
        // A report-only request skips the open tickets, so PMS returns no filter choices; overview brings them.
        let result = dashboard_action(
            &pms,
            "getData",
            &filters,
            json!({
                "sections": ["overview", "report"],
                "report": { "view": "volume", "period": period, "picked": picked },
            }),
        )
        .await?;
        let report_value = Value::Object(record(js::get(Some(&result), "report")).clone());
        let report = report_value.as_object().unwrap();
        if !js::truthy(report.get("inflow")) || !js::truthy(report.get("completed")) {
            return Err("PMS could not compute the ticket report; try again in a moment.".into());
        }
        let inflow = record(report.get("inflow"));
        let completed = record(report.get("completed"));
        let inflow_summary = record(inflow.get("summary"));
        let completed_summary = record(completed.get("summary"));
        let standing_ids: Vec<String> = js::array(completed.get("standing"))
            .iter()
            .map(|entry| js::to_js_string(js::array(Some(entry)).first()))
            .collect();
        let (category_labels, priority_options, names, scope) = tokio::join!(
            self.picklist_or_empty("HelpDesk", "ticketcategories"),
            self.picklist_or_empty("HelpDesk", "ticketpriorities"),
            self.user_names(&standing_ids),
            self.dashboard_scope(&result),
        );
        let names = names?;
        let frame = report_frame(&report_value, &period);

        let group_rows = |group: &str| -> Vec<Value> {
            let created = record(record(inflow.get("groups")).get(group));
            let done = record(record(completed.get("groups")).get(group));
            let mut keys: Vec<String> = Vec::new();
            for key in js::keys(created).into_iter().chain(js::keys(done)) {
                if !keys.contains(key) {
                    keys.push(key.clone());
                }
            }
            keys.into_iter()
                .map(|key| {
                    let a = record(created.get(&key));
                    let b = record(done.get(&key));
                    let n = |r: &js::Record, k: &str| js::num(js::num_or_zero(r.get(k)));
                    json!({
                        "key": key,
                        "label": if group == "category" { label_of(&category_labels, &key) } else { key.clone() },
                        "created": n(a, "created"),
                        "done": n(a, "done"),
                        "open": n(a, "open"),
                        "overdue": n(a, "overdue"),
                        "completed": n(b, "completed"),
                        "previousCompleted": n(b, "previous"),
                    })
                })
                .collect()
        };

        let bug_rows = |group: &str| -> Vec<Value> {
            let labels = record(record(inflow.get("labels")).get(group));
            let mut rows: Vec<(String, String, f64)> = count_entries(record(inflow.get("bugs")).get(group))
                .into_iter()
                .map(|(value, count)| {
                    let label = crate::records::field(labels, &value);
                    let label = if label.is_empty() { value.clone() } else { label };
                    (value, label, count)
                })
                .collect();
            rows.sort_by(|a, b| {
                let unset = |v: &str| i32::from(v.is_empty());
                (unset(&a.0) - unset(&b.0))
                    .cmp(&0)
                    .then_with(|| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
            });
            rows.into_iter()
                .map(|(value, label, count)| json!({ "value": value, "label": label, "count": js::num(count) }))
                .collect()
        };

        let inflow_trend = record(inflow.get("trend"));
        let completed_trend = record(completed.get("trend"));
        let types = record(inflow.get("types"));
        let priorities = record(inflow.get("priorities"));
        let mut per_bucket_priorities: Vec<Vec<(String, f64)>> = Vec::new();
        let trend: Vec<Value> = js::array(frame.get("buckets"))
            .iter()
            .map(|bucket| {
                let bucket = bucket.as_str().unwrap_or_default();
                let bucket_types = record(types.get(bucket));
                let entries = count_entries(priorities.get(bucket));
                let bucket_priorities: Map<String, Value> =
                    entries.iter().map(|(k, v)| (k.clone(), js::num(*v))).collect();
                per_bucket_priorities.push(entries);
                json!({
                    "bucket": bucket,
                    "created": js::num(js::num_or_zero(inflow_trend.get(bucket))),
                    "completed": js::num(js::num_or_zero(completed_trend.get(bucket))),
                    "types": TICKET_TYPES.iter().map(|t| ((*t).to_string(), js::num(js::num_or_zero(bucket_types.get(*t))))).collect::<Map<_, _>>(),
                    "priorities": bucket_priorities,
                })
            })
            .collect();
        let n = |r: &js::Record, k: &str| js::num(js::num_or_zero(r.get(k)));
        let me = pms.user().map(|u| u.id);
        Ok(json!({
            "scope": scope,
            "frame": frame,
            "created": n(inflow_summary, "created"),
            "previousCreated": n(inflow_summary, "previous_created"),
            "open": n(inflow_summary, "open"),
            "overdue": n(inflow_summary, "overdue"),
            "completed": n(completed_summary, "completed"),
            "previousCompleted": n(completed_summary, "previous_completed"),
            "trend": trend,
            "priorities": priority_series(&priority_options, &per_bucket_priorities),
            "groups": REPORT_GROUPS.iter().map(|g| ((*g).to_string(), Value::Array(group_rows(g)))).collect::<Map<_, _>>(),
            "bugs": BUG_GROUPS.iter().map(|g| ((*g).to_string(), Value::Array(bug_rows(g)))).collect::<Map<_, _>>(),
            "standing": standing_of(completed.get("standing"), me.as_deref(), &names),
        }))
    }

    /// The tickets behind one count of the report, newest first.
    pub async fn dashboard_drill(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let filters = filters_arg(map.get("filters"), "filters")?;
        let source = args::one_of(map.get("source"), "source", &["created", "completed"])?;
        let bucket = args::string(map.get("bucket"), "bucket", 1, 20)?;
        let until = args::string(map.get("until"), "until", 0, 40)?;
        let state = args::one_of(map.get("state"), "state", &["", "done", "open", "overdue"])?;
        let groups: Vec<&str> =
            std::iter::once("").chain(REPORT_GROUPS).chain(BUG_GROUPS).collect();
        let group = args::one_of(map.get("group"), "group", &groups)?;
        let key = args::string(map.get("key"), "key", 0, 300)?;
        let page = args::int(map.get("page"), "page", 1)?;
        let pms = self.connected_client().await?;
        let result = dashboard_action(
            &pms,
            if source == "created" { "getInflowTickets" } else { "getCompletedTickets" },
            &filters,
            json!({ "drill": {
                "bucket": bucket, "until": until, "state": state, "group": group, "key": key, "page": page,
            }}),
        )
        .await?;
        let either = |ticket: &Value, a: &str, b: &str| {
            let first = field_in(Some(ticket), a);
            if first.is_empty() { field_in(Some(ticket), b) } else { first }
        };
        let rows: Vec<Value> = js::array(js::get(Some(&result), "tickets"))
            .iter()
            .map(|entry| {
                let ticket = Value::Object(record(Some(entry)).clone());
                json!({
                    "id": field_in(Some(&ticket), "id"),
                    "number": field_in(Some(&ticket), "ticket_no"),
                    "title": either(&ticket, "title", "ticket_title"),
                    "status": either(&ticket, "status", "ticketstatus"),
                    "project": field_in(Some(&ticket), "project"),
                })
            })
            .collect();
        let page_value = js::num_or_zero(js::get(Some(&result), "page"));
        Ok(json!({
            "rows": rows,
            "total": js::num(js::num_or_zero(js::get(Some(&result), "total"))),
            "page": if page_value == 0.0 { json!(1) } else { js::num(page_value) },
            "pageSize": DRILL_PAGE_SIZE,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standing_uses_competition_ranks() {
        let names = HashMap::from([("2".to_string(), "Two".to_string())]);
        let standing = json!([["1", 9], ["2", 7], ["3", 7], ["4", 5], ["5", 1]]);
        assert_eq!(standing_of(Some(&standing), Some("1"), &names), json!({"top": true}));
        assert_eq!(
            standing_of(Some(&standing), Some("4"), &names),
            json!({"top": false, "name": "3", "rank": 2, "behind": 2, "behindTop3": null})
        );
        assert_eq!(
            standing_of(Some(&standing), Some("9"), &names),
            json!({"top": false, "name": "5", "rank": 5, "behind": 1, "behindTop3": 7})
        );
    }
}
