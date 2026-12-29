//! Report "KPI CS" (`pms-dashboard-kpi.ts`).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::args::{self, Res};
use crate::core::Pms;
use crate::dashboard::DRILL_PAGE_SIZE;
use crate::dashboard_scope::{dashboard_action, filters_arg, report_args, report_frame};
use crate::js::{self, Record};
use crate::records::{field, record};

const ROLES: [&str; 3] = ["reception", "verification", "processing"];
const RESULTS: [&str; 3] = ["paid", "threshold", "excluded"];
static HTTP_URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^https?://").unwrap());

fn rows(value: Option<&Value>) -> Vec<&Record> {
    js::array(value).iter().map(|v| record(Some(v))).collect()
}

fn count(row: &Record, key: &str) -> f64 {
    js::num_or_zero(row.get(key))
}

/// PMS sends null for an amount hidden from the user.
fn amount(value: Option<&Value>) -> Value {
    match value {
        None | Some(Value::Null) => Value::Null,
        other => js::num(js::num_or_zero(other)),
    }
}

fn counts(row: &Record) -> Map<String, Value> {
    [
        ("ticketCount", "ticket_count"),
        ("totalTurns", "total_turns"),
        ("excludedTurns", "excluded_turns"),
        ("thresholdTurns", "threshold_turns"),
        ("paidTurns", "paid_turns"),
    ]
    .iter()
    .map(|(name, key)| ((*name).to_string(), js::num(count(row, key))))
    .collect()
}

fn paid_by_role(row: &Record, hours: &str) -> Value {
    Value::Object(
        ROLES.iter().map(|r| ((*r).to_string(), js::num(count(row, &format!("{hours}_{r}"))))).collect(),
    )
}

/// KPI turns separating the user from the next better rank among the filtered people.
fn behind(people: &[(String, f64)], me_id: &str, rank: f64) -> f64 {
    let Some((_, mine)) = people.iter().find(|(id, _)| id == me_id) else {
        return 0.0;
    };
    if rank <= 1.0 {
        return 0.0;
    }
    people
        .iter()
        .map(|(_, paid)| *paid)
        .filter(|paid| paid > mine)
        .fold(None, |min: Option<f64>, paid| Some(min.map_or(paid, |m| m.min(paid))))
        .map_or(0.0, |min| min - mine)
}

impl Pms {
    /// Paid ticket turns per person in the picked period, the top 20 and the user's own counters.
    pub async fn dashboard_kpi(&self, input: Option<&Value>) -> Res<Value> {
        let (filters, period, picked) = report_args(input)?;
        let pms = self.connected_client().await?;
        let result = dashboard_action(
            &pms,
            "getData",
            &filters,
            json!({
                "sections": ["overview", "report"],
                "report": { "view": "kpi", "period": period, "picked": picked },
            }),
        )
        .await?;
        let report = Value::Object(record(js::get(Some(&result), "report")).clone());
        if !js::truthy(report.get("kpi")) {
            return Err("PMS could not compute the ticket KPI report; try again in a moment.".into());
        }
        let kpi = record(report.get("kpi"));
        let me_id = pms.user_id();
        let people_rows = rows(kpi.get("rows"));
        let people: Vec<Value> = people_rows
            .iter()
            .map(|row| {
                let mut out = counts(row);
                out.insert("userId".into(), json!(field(row, "user_id")));
                out.insert("name".into(), json!(field(row, "full_name")));
                out.insert("department".into(), json!(field(row, "users_department")));
                out.insert("departmentLabel".into(), json!(field(row, "department_label")));
                out.insert("paid".into(), json!({ "in": paid_by_role(row, "in"), "out": paid_by_role(row, "out") }));
                out.insert("kpiAmount".into(), amount(row.get("kpi_amount")));
                Value::Object(out)
            })
            .collect();
        let paid: Vec<(String, f64)> =
            people_rows.iter().map(|row| (field(row, "user_id"), count(row, "paid_turns"))).collect();
        let me = record(kpi.get("me"));
        let rank = count(me, "rank");
        let mut mine = counts(me);
        mine.insert("rank".into(), js::num(rank));
        mine.insert("behind".into(), js::num(behind(&paid, &me_id, rank)));
        mine.insert("inHoursTurns".into(), js::num(count(me, "in_hours_turns")));
        mine.insert("outHoursTurns".into(), js::num(count(me, "out_hours_turns")));
        mine.insert("kpiAmount".into(), amount(me.get("kpi_amount")));
        let pays_reward = kpi.get("pays_reward") == Some(&Value::Bool(true));
        let base_url = pms.account.base_url.clone();
        let ranking: Vec<Value> = rows(kpi.get("ranking"))
            .iter()
            .map(|row| {
                // Avatars are storage paths under the PMS root, served without the session.
                let avatar = field(row, "avatar").trim_start_matches('/').to_string();
                json!({
                    "userId": field(row, "user_id"),
                    "name": field(row, "full_name"),
                    "departmentLabel": field(row, "department_label"),
                    "paidTurns": js::num(count(row, "paid_turns")),
                    "rank": js::num(count(row, "rank")),
                    "avatar": if avatar.is_empty() || HTTP_URL.is_match(&avatar) { avatar } else { format!("{base_url}/{avatar}") },
                })
            })
            .collect();
        Ok(json!({
            "scope": self.dashboard_scope(&result).await,
            "frame": report_frame(&report, &period),
            "picked": field(kpi, "picked"),
            "meId": me_id,
            "paysReward": pays_reward,
            "canSeeAmounts": pays_reward && kpi.get("can_see_amounts") == Some(&Value::Bool(true)),
            "rows": people,
            "ranking": ranking,
            "me": mine,
        }))
    }

    /// One page of the turns behind a KPI count, latest closed first.
    pub async fn dashboard_kpi_drill(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let filters = filters_arg(map.get("filters"), "filters")?;
        let bucket = args::string(map.get("bucket"), "bucket", 1, 20)?;
        let page = args::int(map.get("page"), "page", 1)?;
        let user = args::id_or_empty(map.get("user"), "user")?;
        let role = args::one_of(map.get("role"), "role", &["", "reception", "verification", "processing"])?;
        let hours = args::one_of(map.get("hours"), "hours", &["", "in", "out"])?;
        let result_filter = args::one_of(map.get("result"), "result", &["", "paid", "threshold", "excluded"])?;
        let mine = args::boolean(map.get("mine"), "mine")?;
        let pms = self.connected_client().await?;
        let mut drill = json!({
            "bucket": bucket,
            "page": page,
            "user": if user.is_empty() { json!(0) } else { js::num(js::string_to_number(&user)) },
            "role": role,
            "hours": hours,
            "result": result_filter,
        });
        if mine {
            drill["mine"] = json!(1);
        }
        let result = dashboard_action(&pms, "getKpiTurns", &filters, json!({ "drill": drill })).await?;
        let holders = record(js::get(Some(&result), "people"));
        let turns: Vec<Value> = rows(js::get(Some(&result), "tickets"))
            .iter()
            .map(|turn| {
                let user_id = field(turn, "user_id");
                let outcome = field(turn, "result");
                let person_name = field(record(holders.get(&user_id)), "name");
                json!({
                    "id": field(turn, "id"),
                    "number": field(turn, "ticket_no"),
                    "title": field(turn, "title"),
                    "status": field(turn, "status"),
                    "project": field(turn, "project"),
                    "company": field(turn, "company"),
                    "userId": user_id,
                    "personName": person_name,
                    "role": field(turn, "role"),
                    "moment": field(turn, "moment"),
                    "outOfHours": turn.get("is_out_hours") == Some(&Value::Bool(true)),
                    "closedAt": field(turn, "closed_at"),
                    "price": amount(turn.get("price")),
                    "result": RESULTS.iter().find(|r| **r == outcome).copied().unwrap_or("excluded"),
                    "resultLabel": field(turn, "result_label"),
                    "reason": field(turn, "reason"),
                })
            })
            .collect();
        let page_value = js::num_or_zero(js::get(Some(&result), "page"));
        Ok(json!({
            "rows": turns,
            "total": js::num(js::num_or_zero(js::get(Some(&result), "total"))),
            "page": if page_value == 0.0 { json!(1) } else { js::num(page_value) },
            "pageSize": DRILL_PAGE_SIZE,
        }))
    }
}
