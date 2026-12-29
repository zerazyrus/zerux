//! Daily and weekly work reports from my timesheets (`pms-reports.ts`).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::args::{self, Res};
use crate::client::PmsClient;
use crate::core::Pms;
use crate::dates;
use crate::js::{self, Record};
use crate::records::{field, record, strip_ws_prefix};

/// `[Project] rest` titles carry a shorter project tag than `related_project`.
static TITLE_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*\[([^\]]+)\]\s*([^\n\r\u{2028}\u{2029}]+?)\s*$").unwrap());

#[derive(Clone, Debug)]
pub struct Entry {
    pub module: &'static str,
    pub record_id: String,
    pub hours: f64,
    pub project_label: String,
    pub notes: Vec<String>,
    pub name: String,
    pub status: String,
}

impl Entry {
    pub fn to_json(&self) -> Value {
        json!({
            "module": self.module,
            "recordId": self.record_id,
            "hours": js::num(self.hours),
            "projectLabel": self.project_label,
            "notes": self.notes,
            "name": self.name,
            "status": self.status,
        })
    }
}

fn name_fields(module: &str) -> (&'static str, &'static str) {
    match module {
        "HelpDesk" => ("ticket_title", "ticketstatus"),
        "ProjectTask" => ("projecttaskname", "projecttaskstatus"),
        _ => ("subject", "taskstatus"),
    }
}

fn module_of(row: &Record) -> &'static str {
    if !field(row, "related_toticket_title_id").is_empty() {
        return "HelpDesk";
    }
    if field(row, "related_toprojecttaskstatus_id").is_empty() { "Calendar" } else { "ProjectTask" }
}

/// Entries by project tag, first-seen order: the title's `[tag]`, else the timesheet project.
pub fn group_by_project(entries: &[Entry]) -> Vec<(String, Vec<(&Entry, String)>)> {
    let mut groups: Vec<(String, Vec<(&Entry, String)>)> = Vec::new();
    for entry in entries {
        let tagged = TITLE_TAG.captures(&entry.name);
        let tag = tagged.as_ref().map(|c| js::trim(&c[1]).to_string()).unwrap_or_default();
        let project = if !tag.is_empty() { tag } else { entry.project_label.clone() };
        let rest = tagged.as_ref().map(|c| js::trim(&c[2]).to_string()).unwrap_or_default();
        let title = if rest.is_empty() { entry.name.clone() } else { rest };
        match groups.iter_mut().find(|(p, _)| *p == project) {
            Some((_, list)) => list.push((entry, title)),
            None => groups.push((project, vec![(entry, title)])),
        }
    }
    groups
}

fn project_tag(project: &str) -> &str {
    if project.is_empty() { "Khác" } else { project }
}

/// Team style: one task per line, `- [Project] task`, a blank line between projects.
pub fn draft_description(kind: &str, entries: &[Entry]) -> String {
    let body = group_by_project(entries)
        .iter()
        .map(|(project, tasks)| {
            tasks
                .iter()
                .map(|(_, title)| format!("- [{}] {title}", project_tag(project)))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    if kind == "day" { body } else { format!("Đã thực hiện\n{body}\n\nDự kiến tuần sau\n- ") }
}

/// The report rules the AI writer follows, as the `/pms` skill applies them.
pub fn report_prompt(kind: &str, entries: &[Entry], notes: &str) -> String {
    let tasks = group_by_project(entries)
        .iter()
        .map(|(project, list)| {
            list.iter()
                .map(|(entry, title)| {
                    let done = if entry.notes.is_empty() {
                        String::new()
                    } else {
                        format!(" | đã làm: {}", entry.notes.join(" / "))
                    };
                    format!(
                        "[{}] {title} | {} | {}h{done}",
                        project_tag(project),
                        entry.status,
                        js::number_to_string(entry.hours)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let weekly = if kind == "week" {
        "Output has two sections, each heading on its own line: \"Đã thực hiện\" then a blank line-separated \"Dự kiến tuần sau\". Under \"Dự kiến tuần sau\" list follow-ups inferred from tasks not yet Completed; if unsure, leave a single \"- \"."
    } else {
        "Output only the task lines, no heading."
    };
    let notes = js::trim(notes);
    let extra = if notes.is_empty() {
        String::new()
    } else {
        format!("\nExtra instructions from the user:\n{notes}\n")
    };
    format!(
        "Write the description of a CloudGO PMS {} work report in Vietnamese.

Rules:
- One task per line: \"- [Project] short task description\". Never join several tasks on one line with \"&\".
- Keep tasks of the same project together, in input order; exactly one blank line between projects.
- Project label short and capitalized, technical suffixes dropped: \"nova_UAT\" or \"Shop NOVA - Plus\" -> \"Nova\", \"Demo CRM 2025\" -> \"Demo\", \"XYZ 2024\" -> \"XYZ\", \"Nhà thuốc Mẫu 2025\" -> \"Nhà thuốc Mẫu\". A \"(Customer)\" prefix in a title is the project.
- Shorten each task in end-user language: drop filler (\"Kiểm tra và xử lý\" -> \"Xử lý\", \"Lỗi khi import\" -> \"Lỗi import\"), drop prefixes like \"Lead_\", no file/class/SQL names. Keep a ticket number only at the end as \"(#12345)\".
- {weekly}
- Output only the description text, no preamble, no code fence.
{extra}
Tasks (project | title | status | hours | what was done):
{tasks}",
        if kind == "day" { "daily" } else { "weekly" }
    )
}

/// The report period: the day itself, or Monday..Sunday of its ISO week.
fn span(kind: &str, date: &str) -> (String, String, Option<u32>) {
    let (start, end, week) = dates::iso_week(date);
    if kind == "day" { (date.to_string(), date.to_string(), week) } else { (start, end, week) }
}

fn slash_date(date: &str) -> String {
    date.split('-').rev().collect::<Vec<_>>().join("/")
}

async fn list_open_api(pms: &PmsClient, module: &str, filters: Value, max_rows: usize) -> Res<Vec<Record>> {
    let payload = pms
        .open_api(
            "list",
            &[("module", module.into()), ("filters", filters.to_string()), ("max_rows", max_rows.to_string())],
            None,
        )
        .await?;
    Ok(js::array(payload.get("entry_list")).iter().map(|row| record(Some(row)).clone()).collect())
}

/// My timesheets on each day, merged per logged record. PMS filters CPTimeSheets reliably only by
/// one `apply_date`, so a week is seven queries.
async fn collect_entries(pms: &PmsClient, days: &[String]) -> Res<(Vec<Entry>, Map<String, Value>)> {
    let me = pms.user_id();
    let rows_by_day = futures::future::try_join_all(days.iter().map(|day| {
        list_open_api(
            pms,
            "CPTimeSheets",
            json!([
                { "name": "main_owner_id", "value": me, "operator": "e" },
                { "name": "apply_date", "value": day, "operator": "e" },
            ]),
            100,
        )
    }))
    .await?;
    let mut per_day: Vec<(String, f64)> = Vec::new();
    let mut merged: Vec<(String, Entry)> = Vec::new();
    for (index, rows) in rows_by_day.iter().enumerate() {
        let day = days[index].clone();
        let mut sum = 0.0;
        for row in rows {
            let record_id = field(row, "related_to");
            if record_id.is_empty() {
                continue;
            }
            let hours = js::num_or_zero(Some(&Value::String(field(row, "total_hours"))));
            sum += hours;
            let module = module_of(row);
            let key = format!("{module}:{record_id}");
            let position = merged.iter().position(|(k, _)| *k == key).unwrap_or_else(|| {
                merged.push((
                    key,
                    Entry {
                        module,
                        record_id,
                        hours: 0.0,
                        project_label: field(row, "related_project_label"),
                        notes: Vec::new(),
                        name: String::new(),
                        status: String::new(),
                    },
                ));
                merged.len() - 1
            });
            let entry = &mut merged[position].1;
            entry.hours += hours;
            let note = field(row, "description");
            if !note.is_empty() && !entry.notes.contains(&note) {
                entry.notes.push(note);
            }
        }
        match per_day.iter_mut().find(|(d, _)| *d == day) {
            Some(slot) => slot.1 = sum,
            None => per_day.push((day, sum)),
        }
    }
    let mut entries = futures::future::join_all(merged.into_iter().map(|(_, mut entry)| async move {
        let (name_field, status_field) = name_fields(entry.module);
        let rec = pms
            .open_api("retrieve", &[("module", entry.module.into()), ("record", entry.record_id.clone())], None)
            .await
            .map(|payload| record(js::present(payload.get("data"))).clone())
            .unwrap_or_default();
        entry.hours = js::round2(entry.hours);
        let name = [field(&rec, name_field), field(&rec, "label")].into_iter().find(|n| !n.is_empty());
        entry.name = name.unwrap_or_else(|| format!("#{}", entry.record_id));
        entry.status = field(&rec, status_field);
        entry
    }))
    .await;
    entries.sort_by(|a, b| b.hours.partial_cmp(&a.hours).unwrap_or(std::cmp::Ordering::Equal));
    let per_day = per_day.into_iter().map(|(d, h)| (d, js::num(js::round2(h)))).collect();
    Ok((entries, per_day))
}

async fn existing_reports(pms: &PmsClient, kind: &str, start: &str) -> Res<Vec<Value>> {
    let rows = list_open_api(
        pms,
        "CPReportTask",
        json!([
            { "name": "main_owner_id", "value": pms.user_id(), "operator": "e" },
            { "name": if kind == "day" { "apply_date" } else { "start_date" }, "value": start, "operator": "e" },
            { "name": "cpreporttask_type", "value": kind, "operator": "e" },
        ]),
        5,
    )
    .await?;
    Ok(rows
        .iter()
        .map(|row| {
            let id = strip_ws_prefix(&field(row, "id"));
            let number = field(row, "cpreporttask_no");
            let number = if number.is_empty() { id.clone() } else { number };
            let url = format!("{}/index.php?module=CPReportTask&view=Detail&record={id}", pms.account.base_url);
            json!({
                "id": id,
                "number": number,
                "status": field(row, "cpreporttask_status"),
                "url": url,
            })
        })
        .collect())
}

pub struct Preview {
    pub json: Value,
    pub kind: String,
    pub entries: Vec<Entry>,
}

impl Pms {
    pub async fn report_preview_data(&self, kind: &str, date: &str) -> Res<Preview> {
        let pms = self.connected_client().await?;
        let (start, end, week) = span(kind, date);
        let days = dates::days_between(&start, &end);
        let (collected, existing) = tokio::try_join!(
            collect_entries(&pms, &days),
            existing_reports(&pms, kind, &start),
        )?;
        let (entries, per_day) = collected;
        let user_name = pms.user().map_or_else(|| pms.account.username.clone(), |u| u.name);
        let total = entries.iter().fold(0.0, |sum, e| sum + e.hours);
        let week_value = week.map_or(Value::Null, |w| json!(w));
        let week_text = week.map_or_else(|| "NaN".to_string(), |w| w.to_string());
        let name = if kind == "day" {
            format!("{user_name} - Báo cáo {}", slash_date(&start))
        } else {
            format!("{user_name} - Báo cáo tuần {week_text} ({} - {})", slash_date(&start), slash_date(&end))
        };
        let json = json!({
            "type": kind,
            "start": start,
            "end": end,
            "week": week_value,
            "totalHours": js::num(js::round2(total)),
            "perDay": per_day,
            "entries": entries.iter().map(Entry::to_json).collect::<Vec<_>>(),
            "existing": existing,
            "managerIds": pms.manager_ids(),
            "name": name,
            "description": draft_description(kind, &entries),
        });
        Ok(Preview { json, kind: kind.to_string(), entries })
    }

    pub async fn report_preview(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let kind = args::one_of(map.get("type"), "type", &["day", "week"])?;
        let date = args::date(map.get("date"), "date")?;
        Ok(self.report_preview_data(&kind, &date).await?.json)
    }

    /// Creates the CPReportTask. Owners match the web form: me first (PMS takes the first owner as
    /// main_owner_id), then my managers, then extra recipients.
    pub async fn submit_report(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let kind = args::one_of(map.get("type"), "type", &["day", "week"])?;
        let date = args::date(map.get("date"), "date")?;
        let name = args::trimmed(map.get("name"), "name", 1, 255)?;
        let description = args::trimmed(map.get("description"), "description", 1, 20_000)?;
        let recipients = args::list(map.get("recipientIds"), "recipientIds", 20, args::id)?;
        let excluded = args::optional(map.get("excludedManagerIds"), |v| {
            args::list(v, "excludedManagerIds", 20, args::id)
        })?
        .unwrap_or_default();
        let draft = args::boolean(map.get("draft"), "draft")?;
        let pms = self.connected_client().await?;
        let me = pms.user_id();
        let (start, end, _) = span(&kind, &date);
        let days = dates::days_between(&start, &end);
        let (collected, existing) = tokio::try_join!(
            collect_entries(&pms, &days),
            existing_reports(&pms, &kind, &start),
        )?;
        let (entries, _) = collected;
        if !existing.is_empty() {
            let numbers: Vec<String> = existing.iter().map(|r| crate::records::field_of(r.get("number"))).collect();
            return Err(format!("Already reported: {}.", numbers.join(", ")));
        }
        if entries.is_empty() {
            return Err("No time logged in this period.".into());
        }
        let mut owners: Vec<String> = Vec::new();
        let managers = pms.manager_ids().into_iter().filter(|id| !excluded.contains(id));
        for id in std::iter::once(me).chain(managers).chain(recipients) {
            if !owners.contains(&id) {
                owners.push(id);
            }
        }
        let created = pms
            .open_api(
                "create",
                &[("module", "CPReportTask".into())],
                Some(json!({
                    "module": "CPReportTask",
                    "data": {
                        "name": name,
                        "description": description,
                        "cpreporttask_type": kind,
                        "cpreporttask_status": if draft { "Draft" } else { "Reported" },
                        // 'project' files everything under "Không xác định" (server bug).
                        "cpreporttask_group_by": "taskstatus",
                        "apply_date": start,
                        "start_date": start,
                        "end_date": end,
                        "assigned_user_id": owners.iter().map(|id| format!("Users:{id}")).collect::<Vec<_>>().join(","),
                        "cpreporttask_task_current": entries.iter().map(|e| json!({
                            "module": e.module,
                            "record_id": e.record_id,
                            "mode": "current",
                        })).collect::<Vec<_>>(),
                        "cpreporttask_task_up_coming": [],
                    },
                })),
            )
            .await?;
        let id = [field(&created, "record_id"), field(record(js::present(created.get("data"))), "record_id")]
            .into_iter()
            .find(|id| !id.is_empty())
            .unwrap_or_default();
        let url = if id.is_empty() {
            Value::Null
        } else {
            json!(format!("{}/index.php?module=CPReportTask&view=Detail&record={id}", pms.account.base_url))
        };
        Ok(json!({ "id": id, "url": url }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, project: &str, hours: f64, notes: &[&str], status: &str) -> Entry {
        Entry {
            module: "ProjectTask",
            record_id: "1".into(),
            hours,
            project_label: project.into(),
            notes: notes.iter().map(|n| n.to_string()).collect(),
            name: name.into(),
            status: status.into(),
        }
    }

    #[test]
    fn titles_group_by_tag_then_project() {
        let entries = [
            entry("[Nova] Fix import", "Shop NOVA - Plus", 2.0, &[], "Completed"),
            entry("Popup lỗi", "XYZ 2024", 1.5, &["a", "b"], "In Progress"),
            entry("[Nova]   Báo cáo  ", "", 1.0, &[], "Open"),
            entry("Họp", "", 0.25, &[], ""),
        ];
        assert_eq!(
            draft_description("day", &entries),
            "- [Nova] Fix import\n- [Nova] Báo cáo\n\n- [XYZ 2024] Popup lỗi\n\n- [Khác] Họp"
        );
        assert!(draft_description("week", &entries).starts_with("Đã thực hiện\n- [Nova] Fix import"));
        assert!(draft_description("week", &entries).ends_with("\n\nDự kiến tuần sau\n- "));
    }
}
