//! Ticket workflow rules (`pms-ticket-rules.ts`), mirroring pms2019 `HelpDesk_TicketForm_Model` +
//! TicketFormRules.js, which the web status modal enforces in JS only.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde_json::{Map, Value, json};

use crate::js::{self, Record};

pub const STATUS_PHASES: [(&str, &[&str]); 4] = [
    ("reception", &["Open", "Wait For Verifying", "Assigned", "Reopen"]),
    ("processing", &["In Progress", "Wait For Response", "Pending", "Follow Up"]),
    ("testing", &["Testing", "Pending Golive"]),
    ("closing", &["Wait Close", "Closed", "Cancel", "Reject"]),
];
pub const TERMINATED_STATUSES: [&str; 2] = ["Cancel", "Reject"];
const ISSUE_CATEGORIES: [&str; 2] = ["Bug", "Change Request"];

/// Statuses at/after `from` in phase order (Reopen ranks as Open), terminated excluded.
fn statuses_from(from: &str) -> Vec<String> {
    let ordered: Vec<&str> = STATUS_PHASES
        .iter()
        .flat_map(|(_, list)| list.iter().copied())
        .filter(|s| !TERMINATED_STATUSES.contains(s))
        .collect();
    let index = |s: &str| ordered.iter().position(|o| *o == s).map_or(-1, |i| i as i64);
    let start = index(from);
    ordered
        .iter()
        .filter(|s| index(if **s == "Reopen" { "Open" } else { s }) >= start)
        .map(|s| s.to_string())
        .collect()
}

type Conditions = Vec<(&'static str, Vec<String>)>;

pub struct FieldRule {
    pub field: &'static str,
    pub label: &'static str,
    pub kind: &'static str,
    show: Conditions,
    require: Conditions,
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

pub static FORM_FIELD_RULES: LazyLock<Vec<FieldRule>> = LazyLock::new(|| {
    let issue = || vec![("ticketcategories", strings(&ISSUE_CATEGORIES))];
    let bug = || vec![("ticketcategories", strings(&["Bug"]))];
    let rule = |field, label, kind, show, require| FieldRule { field, label, kind, show, require };
    vec![
        rule("description", "Mô tả", "textarea", vec![], bug()),
        rule("related_project", "Dự án", "reference", vec![], vec![("ticketcategories", strings(&["Bug", "Improve"]))]),
        rule("related_cpinstance", "Link cài đặt", "reference", vec![], vec![("ticketcategories", strings(&["Bug", "Improve"]))]),
        rule("ticketseverities", "Mức độ nghiêm trọng", "picklist", bug(), bug()),
        rule("helpdesk_bug_type", "Phân loại lỗi", "picklist", bug(), bug()),
        rule("steps_to_reproduce", "Các bước lặp case", "textarea", bug(), bug()),
        rule("expected_result", "Kết quả mong đợi", "textarea", bug(), bug()),
        rule("actual_result", "Kết quả thực tế", "textarea", bug(), bug()),
        rule("expected_date", "Ngày mong muốn hoàn thành", "date", vec![], vec![("ticketpriorities", strings(&["High", "Urgent"]))]),
        rule("helpdesk_detection_phase", "Giai đoạn phát hiện", "picklist", issue(), issue()),
        rule("helpdesk_error_cause", "Nguyên nhân vấn đề", "picklist", issue(), {
            let mut c = issue();
            c.push(("ticketstatus", statuses_from("Wait For Verifying")));
            c
        }),
        rule("helpdesk_error_note", "Ghi chú nguyên nhân vấn đề", "textarea", issue(), {
            let mut c = issue();
            c.push(("helpdesk_error_cause", strings(&["ec_other"])));
            c
        }),
        rule("verification_user_id", "Người xác minh", "user", vec![], vec![("ticketstatus", statuses_from("Wait For Verifying"))]),
        rule("processing_user_id", "Người xử lý", "user", vec![], vec![("ticketstatus", statuses_from("Assigned"))]),
        rule("expected_doneline", "Ngày dự kiến hoàn thành", "date", vec![], vec![("ticketstatus", statuses_from("In Progress"))]),
        rule("cancel_reason", "Lý do hủy", "textarea", vec![], vec![("ticketstatus", strings(&TERMINATED_STATUSES))]),
    ]
});

pub fn rule_kind(field: &str) -> Option<&'static str> {
    FORM_FIELD_RULES.iter().find(|r| r.field == field).map(|r| r.kind)
}

/// Assigned To follows these users in order (first = main owner).
pub const ASSIGNMENT_USER_FIELDS: [&str; 3] =
    ["processing_user_id", "verification_user_id", "reception_user_id"];

/// Scalar ticket values the rules read.
pub type Values = HashMap<String, String>;

fn value<'a>(values: &'a Values, key: &str) -> &'a str {
    values.get(key).map_or("", String::as_str)
}

/// `{ ...values, ...data }`.
pub fn merged(values: &Values, data: &Map<String, Value>) -> Values {
    let mut out = values.clone();
    for (key, v) in data {
        out.insert(key.clone(), v.as_str().unwrap_or_default().to_string());
    }
    out
}

fn matches(conditions: &Conditions, values: &Values) -> bool {
    conditions.iter().all(|(field, allowed)| allowed.iter().any(|a| a == value(values, field)))
}

/// Every visible field the status modal would require but is empty (user refs store "0" when unset).
pub fn form_missing(values: &Values) -> Vec<Value> {
    FORM_FIELD_RULES
        .iter()
        .filter(|rule| {
            let v = js::trim(value(values, rule.field));
            let empty = v.is_empty() || (rule.kind != "textarea" && v == "0");
            matches(&rule.show, values) && matches(&rule.require, values) && empty
        })
        .map(|rule| json!({ "field": rule.field, "label": rule.label, "kind": rule.kind }))
        .collect()
}

/// Issue cause follows the detection phase while still empty (TicketForm.js auto-fill).
pub fn autofill_error_cause(values: &Values, data: &mut Map<String, Value>) {
    if !js::trim(value(values, "helpdesk_error_cause")).is_empty() {
        return;
    }
    if value(values, "ticketcategories") != "Bug" {
        return;
    }
    let cause = match value(values, "helpdesk_detection_phase") {
        "dp_internal_test" => "ec_implementation",
        "dp_uat" | "dp_production" => "ec_testing_missed",
        _ => return,
    };
    data.insert("helpdesk_error_cause".into(), json!(cause));
}

fn assignment_owner_ids(values: &Values) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for field in ASSIGNMENT_USER_FIELDS {
        let id = js::trim(value(values, field));
        if !id.is_empty() && id != "0" {
            let owner = format!("Users:{id}");
            if !ids.contains(&owner) {
                ids.push(owner);
            }
        }
    }
    ids
}

/// Rebuilds assigned_user_id like TicketForm.js syncAssignedUsers: assignment users first,
/// hand-added owners kept after. `current_owners` are the ticket's `Users:<id>` owners.
pub fn sync_owners(record: &Values, current_owners: &[String], data: &mut Map<String, Value>) {
    if data.contains_key("assigned_user_id")
        || !ASSIGNMENT_USER_FIELDS.iter().any(|f| data.contains_key(*f))
    {
        return;
    }
    let previous = assignment_owner_ids(record);
    let assignment = assignment_owner_ids(&merged(record, data));
    let extras = current_owners
        .iter()
        .filter(|id| !previous.contains(id) && !assignment.contains(id))
        .cloned();
    let owners: Vec<String> = assignment.iter().cloned().chain(extras).collect();
    if !owners.is_empty() && owners.join(",") != current_owners.join(",") {
        data.insert("assigned_user_id".into(), json!(owners.join(",")));
    }
}

fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => js::number_to_string(n.as_f64().unwrap_or(f64::NAN)),
        _ => String::new(),
    }
}

/// Scalar ticket fields as the rules read them; reference objects collapse to their value.
pub fn ticket_values(record: &Record) -> Values {
    record
        .iter()
        .map(|(key, v)| {
            let scalar = match v {
                Value::Object(map) if map.contains_key("value") => text(map.get("value")),
                other => text(Some(other)),
            };
            (key.clone(), scalar)
        })
        .collect()
}

pub fn owner_ids(record: &Record) -> Vec<String> {
    js::array(record.get("assigned_owners"))
        .iter()
        .map(|owner| text(js::get(Some(owner), "id")))
        .filter(|id| !id.is_empty())
        .collect()
}

/// Ticket category → ProjectTask type when taking it; unmapped ones make the user pick.
pub fn task_type_for_category(category: &str) -> Option<&'static str> {
    match category {
        "Bug" | "Improve" | "Change Request" | "portal_mini_app" => Some("Coding"),
        "Setup" | "support" => Some("System Admin"),
        _ => None,
    }
}

pub fn task_priority_for_ticket(priority: &str) -> &'static str {
    match priority {
        "Low" => "low",
        "High" => "high",
        "Urgent" => "very_high",
        _ => "normal",
    }
}

/// Ticket statuses whose move closes the linked ProjectTask: the processing part is over.
pub fn linked_task_status_for(status: &str) -> Option<&'static str> {
    if TERMINATED_STATUSES.contains(&status) {
        // PMS's picklist value carries the trailing space.
        return Some("Canceled ");
    }
    let closing = STATUS_PHASES[2].1.iter().chain(STATUS_PHASES[3].1.iter());
    closing.into_iter().any(|s| *s == status).then_some("Completed")
}

pub const CLOSED_TASK_STATUSES: [&str; 4] = ["Completed", "Completed Late", "Canceled", "Canceled "];

/// Solution text as `ticket finish` writes it.
pub fn finish_solution(cause: &str, solution: &str) -> String {
    let cause = js::trim(cause);
    let solution = js::trim(solution);
    [
        if cause.is_empty() { String::new() } else { format!("Nguyên nhân:\n{cause}") },
        if solution.is_empty() { String::new() } else { format!("Giải pháp:\n{solution}") },
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n")
}

/// ProjectTask description from a ticket: source, where it happens, repro sections.
pub fn linked_task_description(values: &Values, plain: impl Fn(&str) -> String) -> String {
    let source = format!(
        "Nguồn: Ticket {} — {}",
        value(values, "ticket_no"),
        value(values, "ticket_title")
    );
    let mut parts = vec![js::trim(&source).to_string()];
    let link = ["trial_link", "url", "contact_crm_url"]
        .iter()
        .map(|f| js::trim(value(values, f)))
        .find(|v| !v.is_empty())
        .unwrap_or("");
    if !link.is_empty() {
        parts.push(format!("Link/Nơi gặp: {link}"));
    }
    for (label, field) in [
        ("Mô tả vấn đề", "description"),
        ("Các bước tái hiện", "steps_to_reproduce"),
        ("Kết quả mong đợi", "expected_result"),
        ("Kết quả thực tế", "actual_result"),
    ] {
        let body = plain(value(values, field));
        if !body.is_empty() {
            parts.push(format!("{label}:\n{body}"));
        }
    }
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> Values {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn fields(pairs: &[(&str, &str)]) -> Vec<String> {
        form_missing(&values(pairs)).iter().map(|f| f["field"].as_str().unwrap().to_string()).collect()
    }

    #[test]
    fn form_missing_matches_ts() {
        assert_eq!(
            fields(&[
                ("ticketcategories", "Bug"),
                ("ticketstatus", "In Progress"),
                ("ticketpriorities", "Normal"),
                ("description", "x"),
                ("related_project", "12"),
                ("related_cpinstance", "34"),
                ("processing_user_id", "1234"),
                ("verification_user_id", "0"),
            ]),
            [
                "ticketseverities",
                "helpdesk_bug_type",
                "steps_to_reproduce",
                "expected_result",
                "actual_result",
                "helpdesk_detection_phase",
                "helpdesk_error_cause",
                "verification_user_id",
                "expected_doneline"
            ]
        );
        assert_eq!(
            fields(&[("ticketcategories", "support"), ("ticketstatus", "Assigned"), ("ticketpriorities", "High")]),
            ["expected_date", "verification_user_id", "processing_user_id"]
        );
        assert_eq!(
            fields(&[("ticketcategories", "support"), ("ticketstatus", "Cancel"), ("ticketpriorities", "Low")]),
            ["cancel_reason"]
        );
        assert!(fields(&[("ticketcategories", "support"), ("ticketstatus", "Reopen")]).is_empty());
    }

    #[test]
    fn autofill_and_owner_sync_match_ts() {
        let mut data = Map::new();
        autofill_error_cause(&values(&[("ticketcategories", "Bug"), ("helpdesk_detection_phase", "dp_uat")]), &mut data);
        assert_eq!(Value::Object(data), json!({"helpdesk_error_cause": "ec_testing_missed"}));
        let mut kept = Map::new();
        autofill_error_cause(
            &values(&[("ticketcategories", "Bug"), ("helpdesk_detection_phase", "dp_uat"), ("helpdesk_error_cause", "ec_requirement")]),
            &mut kept,
        );
        assert!(kept.is_empty());

        let mut data = Map::new();
        data.insert("processing_user_id".into(), json!("1234"));
        sync_owners(
            &values(&[("processing_user_id", "0"), ("verification_user_id", "5678"), ("reception_user_id", "5678")]),
            &["Users:5678".into(), "Users:77".into()],
            &mut data,
        );
        assert_eq!(data["assigned_user_id"], "Users:1234,Users:5678,Users:77");

        let mut data = Map::new();
        data.insert("processing_user_id".into(), json!("1234"));
        sync_owners(
            &values(&[("processing_user_id", "999"), ("verification_user_id", "5678")]),
            &["Users:999".into(), "Users:5678".into()],
            &mut data,
        );
        assert_eq!(data["assigned_user_id"], "Users:1234,Users:5678");
    }

    #[test]
    fn linked_task_status_matches_ts() {
        assert_eq!(linked_task_status_for("In Progress"), None);
        assert_eq!(linked_task_status_for("Testing"), Some("Completed"));
        assert_eq!(linked_task_status_for("Wait Close"), Some("Completed"));
        assert_eq!(linked_task_status_for("Reject"), Some("Canceled "));
    }

    #[test]
    fn finish_text() {
        assert_eq!(finish_solution(" a ", ""), "Nguyên nhân:\na");
        assert_eq!(finish_solution("a", "b"), "Nguyên nhân:\na\n\nGiải pháp:\nb");
        assert_eq!(finish_solution(" ", " "), "");
    }
}
