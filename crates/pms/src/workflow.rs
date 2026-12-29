//! Ticket saves, take/finish and linked tasks (`pms-ticket-workflow.ts`, `pms-linked-task.ts`).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::args::{self, Res};
use crate::client::{PmsClient, retrieved};
use crate::core::Pms;
use crate::dates;
use crate::js::{self, Record};
use crate::records::{field, html_to_text, record, saved_record_id, strip_ws_prefix, task_status_fields};
use crate::ticket_rules::{
    ASSIGNMENT_USER_FIELDS, CLOSED_TASK_STATUSES, Values, autofill_error_cause, finish_solution,
    form_missing, linked_task_description, linked_task_status_for, merged, owner_ids, sync_owners,
    task_priority_for_ticket, task_type_for_category, ticket_values,
};

static FIELD_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z_]+$").unwrap());
const LINKED_TASK_SCAN: usize = 100;
const LINKED_TASK_FALLBACK_SCAN: usize = 30;

fn fields_arg(value: Option<&Value>) -> Res<Map<String, Value>> {
    args::string_record(value, "fields", &FIELD_KEY, 20_000)
}

pub fn project_of(rec: &Record) -> String {
    let id = field(rec, "related_project");
    if id.is_empty() || id == "0" { String::new() } else { id }
}

/// A created linked task's id, or the task-type choices when none fits.
pub enum Created {
    Id(String),
    NeedsType(Value),
}

struct LinkedTask {
    id: String,
    number: String,
    title: String,
    status: String,
    hours: f64,
    modified: String,
}

impl LinkedTask {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "number": self.number,
            "title": self.title,
            "status": self.status,
            "hours": js::num(self.hours),
        })
    }
}

fn value_text(data: &Map<String, Value>, key: &str) -> String {
    data.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

impl Pms {
    pub async fn retrieve_ticket(&self, pms: &PmsClient, id: &str) -> Res<Record> {
        let payload = pms
            .open_api("retrieve", &[("module", "HelpDesk".into()), ("record", id.into())], None)
            .await?;
        match payload.get("data") {
            Some(Value::Object(rec)) => Ok(rec.clone()),
            Some(Value::Array(_)) => Ok(Map::new()),
            _ => Err(format!("PMS ticket {id} was not found or you cannot view it.")),
        }
    }

    async fn with_options(&self, fields: Vec<Value>) -> Res<Value> {
        let mut out = Vec::with_capacity(fields.len());
        for mut f in fields {
            if f["kind"] == "picklist" {
                let name = f["field"].as_str().unwrap_or_default().to_string();
                f["options"] = Value::Array(self.picklist("HelpDesk", &name).await?);
            }
            out.push(f);
        }
        Ok(json!({ "needs": "fields", "fields": out }))
    }

    /// User fields go through the web SaveAjax (OpenAPI rejects user ids as references) and so does the
    /// description, which only that save keeps whole after a `<`; the rest through OpenAPI; the status move last through CloudWORK, which checks the workflow.
    async fn save_ticket_data(&self, pms: &PmsClient, id: &str, data: &Map<String, Value>) -> Res<()> {
        let status = value_text(data, "ticketstatus");
        let rest: Vec<(&String, &Value)> = data.iter().filter(|(k, _)| *k != "ticketstatus").collect();
        let is_web = |k: &str| k == "description" || ASSIGNMENT_USER_FIELDS.contains(&k);
        let web_fields: Vec<(String, String)> = rest
            .iter()
            .filter(|(k, _)| is_web(k))
            .map(|(k, v)| ((*k).clone(), v.as_str().unwrap_or_default().to_string()))
            .collect();
        let other_fields: Map<String, Value> =
            rest.iter().filter(|(k, _)| !is_web(k)).map(|(k, v)| ((*k).clone(), (*v).clone())).collect();
        if !web_fields.is_empty() {
            let mut form = vec![
                ("module".to_string(), "HelpDesk".to_string()),
                ("action".to_string(), "SaveAjax".to_string()),
                ("record".to_string(), id.to_string()),
            ];
            for (k, v) in web_fields {
                crate::client::form_set(&mut form, &k, v);
            }
            pms.web_action(form).await?;
        }
        if !other_fields.is_empty() {
            let mut fields = other_fields;
            fields.insert("record".into(), json!(id));
            pms.open_api(
                "update",
                &[("module", "HelpDesk".into())],
                Some(json!({ "module": "HelpDesk", "record": id, "data": fields })),
            )
            .await?;
        }
        if !status.is_empty() {
            let result = pms
                .cloud_work(json!({
                    "RequestAction": "updateTicketStatus",
                    "Params": { "ticket_id": js::num(js::string_to_number(id)), "ticketstatus": status },
                }))
                .await?;
            let success = field(&result, "success");
            if success == "2" {
                return Err(format!(
                    "PMS does not allow moving this ticket to \"{status}\" from its current status."
                ));
            }
            if success != "1" {
                let message = field(&result, "message");
                return Err(format!(
                    "PMS did not update the ticket: {}",
                    if message.is_empty() { "unknown error" } else { &message }
                ));
            }
        }
        Ok(())
    }

    /// The current user's ProjectTasks linked to the ticket. Neither API filters on
    /// `related_ticket`, so recent tasks are retrieved one by one and matched here.
    async fn linked_tasks(
        &self,
        pms: &PmsClient,
        ticket_id: &str,
        project_id: &str,
        only_open: bool,
    ) -> Res<Vec<LinkedTask>> {
        let list = pms
            .cloud_work(json!({
                "RequestAction": "getListProjectTask",
                "Params": {
                    "filters": [{ "name": "main_owner_id", "value": pms.user_id(), "operator": "e" }],
                    "paging": { "offset": 0, "max_rows": LINKED_TASK_SCAN },
                },
            }))
            .await?;
        let candidates: Vec<&Record> = js::array(list.get("entry_list"))
            .iter()
            .map(|row| record(Some(row)))
            .filter(|row| {
                !(only_open && CLOSED_TASK_STATUSES.contains(&field(row, "projecttaskstatus").as_str()))
            })
            .collect();
        if project_id.is_empty() {
            return self.match_linked(pms, ticket_id, &candidates).await;
        }
        let in_project: Vec<&Record> =
            candidates.iter().copied().filter(|row| field(row, "projectid") == project_id).collect();
        let found = self.match_linked(pms, ticket_id, &in_project).await?;
        if !found.is_empty() {
            return Ok(found);
        }
        // A task may sit under a contract project rather than the ticket's customer project.
        let others: Vec<&Record> = candidates
            .iter()
            .copied()
            .filter(|row| field(row, "projectid") != project_id)
            .take(LINKED_TASK_FALLBACK_SCAN)
            .collect();
        self.match_linked(pms, ticket_id, &others).await
    }

    async fn match_linked(&self, pms: &PmsClient, ticket_id: &str, rows: &[&Record]) -> Res<Vec<LinkedTask>> {
        let tasks = futures::future::try_join_all(rows.iter().map(|row| async move {
            let id = field(row, "id");
            let data = pms
                .cloud_work(json!({
                    "RequestAction": "retrieveProjectTask",
                    "Params": { "id": js::num(js::string_to_number(&id)) },
                }))
                .await?;
            let rec = retrieved(&data);
            if field(&rec, "related_ticket") != ticket_id {
                return Ok::<_, String>(None);
            }
            let title = field(&rec, "projecttaskname");
            let hours = {
                let total = field(&rec, "totaltime");
                let raw = if total.is_empty() { field(&rec, "projecttaskhours") } else { total };
                js::num_or_zero(Some(&Value::String(raw)))
            };
            Ok(Some(LinkedTask {
                number: field(&rec, "projecttask_no"),
                title: if title.is_empty() { field(row, "projecttaskname") } else { title },
                status: field(&rec, "projecttaskstatus"),
                hours,
                modified: field(&rec, "modifiedtime"),
                id,
            }))
        }))
        .await?;
        let mut tasks: Vec<LinkedTask> = tasks.into_iter().flatten().collect();
        tasks.sort_by(|a, b| crate::collate::locale_compare(&b.modified, &a.modified));
        Ok(tasks)
    }

    /// Closes the open linked tasks once the ticket leaves processing (`ticket finish` rule).
    async fn close_linked_tasks(&self, pms: &PmsClient, rec: &Record, ticket_id: &str, status: &str) -> Res<()> {
        let Some(task_status) = linked_task_status_for(status) else {
            return Ok(());
        };
        let id = strip_ws_prefix(ticket_id);
        let tasks = self.linked_tasks(pms, &id, &project_of(rec), true).await?;
        let today = dates::today();
        futures::future::try_join_all(tasks.iter().map(|task| {
            let mut data = task_status_fields(task_status, &today);
            data.insert("record".into(), json!(task.id));
            let body = json!({ "module": "ProjectTask", "record": task.id, "data": data });
            async move { pms.open_api("update", &[("module", "ProjectTask".into())], Some(body)).await }
        }))
        .await?;
        Ok(())
    }

    /// Status-modal auto-fills + owner sync into `data`; returns what the modal would still require.
    fn prepare_ticket_change(rec: &Record, data: &mut Map<String, Value>) -> Vec<Value> {
        let values = ticket_values(rec);
        autofill_error_cause(&merged(&values, data), data);
        sync_owners(&values, &owner_ids(rec), data);
        form_missing(&merged(&values, data))
    }

    async fn save_change(
        &self,
        pms: &PmsClient,
        ticket_id: &str,
        rec: &Record,
        mut data: Map<String, Value>,
    ) -> Res<Value> {
        let missing = Self::prepare_ticket_change(rec, &mut data);
        if !missing.is_empty() {
            return self.with_options(missing).await;
        }
        self.save_ticket_data(pms, ticket_id, &data).await?;
        let status = value_text(&data, "ticketstatus");
        if !status.is_empty() {
            self.close_linked_tasks(pms, rec, ticket_id, &status).await?;
        }
        Ok(json!({ "needs": null, "detail": self.get_item("ticket", ticket_id).await? }))
    }

    pub async fn save_ticket(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let ticket_id = args::id(map.get("ticketId"), "ticketId")?;
        let status = args::nullable_string(map.get("status"), "status", 1, 100)?;
        let mut data = fields_arg(map.get("fields"))?;
        let pms = self.connected_client().await?;
        let rec = self.retrieve_ticket(&pms, &ticket_id).await?;
        if let Some(status) = status {
            data.insert("ticketstatus".into(), json!(status));
        }
        self.save_change(&pms, &ticket_id, &rec, data).await
    }

    pub async fn finish_ticket(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let ticket_id = args::id(map.get("ticketId"), "ticketId")?;
        let status = args::string(map.get("status"), "status", 1, 100)?;
        let cause = args::string(map.get("cause"), "cause", 0, 20_000)?;
        let solution = args::string(map.get("solution"), "solution", 0, 20_000)?;
        let git_commit = args::string(map.get("gitCommit"), "gitCommit", 0, 2_000)?;
        let mut data = fields_arg(map.get("fields"))?;
        let pms = self.connected_client().await?;
        let rec = self.retrieve_ticket(&pms, &ticket_id).await?;
        data.insert("ticketstatus".into(), json!(status));
        let text = finish_solution(&cause, &solution);
        if !text.is_empty() {
            data.insert("solution".into(), json!(text));
        }
        let commit = js::trim(&git_commit);
        if !commit.is_empty() {
            data.insert("git_commit".into(), json!(commit));
        }
        self.save_change(&pms, &ticket_id, &rec, data).await
    }

    /// `/pms ticket take`: In Progress, Người xử lý = me, Ngày dự kiến hoàn thành when empty, then a
    /// linked ProjectTask. The form check runs before the task is created.
    pub async fn take_ticket(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let ticket_id = args::id(map.get("ticketId"), "ticketId")?;
        let mut data = fields_arg(map.get("fields"))?;
        let task_type = args::nullable_string(map.get("taskType"), "taskType", 1, 100)?;
        let create_task = args::boolean(map.get("createTask"), "createTask")?;
        let pms = self.connected_client().await?;
        let rec = self.retrieve_ticket(&pms, &ticket_id).await?;
        let values = ticket_values(&rec);
        let today = dates::today();
        let get = |key: &str| values.get(key).cloned().unwrap_or_default();
        data.insert("ticketstatus".into(), json!("In Progress"));
        let processing = get("processing_user_id");
        if (processing.is_empty() || processing == "0") && value_text(&data, "processing_user_id").is_empty() {
            data.insert("processing_user_id".into(), json!(pms.user_id()));
        }
        if js::trim(&get("expected_doneline")).is_empty() && value_text(&data, "expected_doneline").is_empty() {
            let expected = js::trim(&get("expected_date")).to_string();
            data.insert(
                "expected_doneline".into(),
                json!(if expected.is_empty() { dates::add_days(&today, 1) } else { expected }),
            );
        }
        let missing = Self::prepare_ticket_change(&rec, &mut data);
        if !missing.is_empty() {
            return self.with_options(missing).await;
        }
        let mut task_id = Value::Null;
        if create_task {
            let end_date = [value_text(&data, "expected_doneline"), get("expected_doneline")]
                .into_iter()
                .find(|d| !d.is_empty())
                .unwrap_or_else(|| dates::add_days(&today, 1));
            match self.create_linked_task(&pms, &ticket_id, &rec, "", task_type.as_deref(), &end_date).await? {
                Created::NeedsType(choices) => return Ok(choices),
                Created::Id(id) => {
                    if !id.is_empty() {
                        task_id = json!(id);
                    }
                }
            }
        }
        self.save_ticket_data(&pms, &ticket_id, &data).await?;
        Ok(json!({ "needs": null, "detail": self.get_item("ticket", &ticket_id).await?, "taskId": task_id }))
    }

    pub async fn ticket_tasks(&self, input: Option<&Value>) -> Res<Value> {
        let id = args::id(input, "")?;
        let pms = self.connected_client().await?;
        let rec = self.retrieve_ticket(&pms, &id).await?;
        let tasks = self.linked_tasks(&pms, &id, &project_of(&rec), false).await?;
        Ok(Value::Array(tasks.iter().map(LinkedTask::to_json).collect()))
    }

    /// A ProjectTask of mine linked to the ticket, in progress; its id or the type choices.
    pub async fn create_linked_task(
        &self,
        pms: &PmsClient,
        ticket_id: &str,
        rec: &Record,
        title: &str,
        task_type: Option<&str>,
        end_date: &str,
    ) -> Res<Created> {
        let values: Values = ticket_values(rec);
        let get = |key: &str| values.get(key).cloned().unwrap_or_default();
        let Some(task_type) = task_type.map(str::to_string).or_else(|| {
            task_type_for_category(&get("ticketcategories")).map(str::to_string)
        }) else {
            let options = self.picklist("ProjectTask", "projecttasktype").await?;
            return Ok(Created::NeedsType(json!({ "needs": "taskType", "options": options })));
        };
        let project_id = project_of(rec);
        if project_id.is_empty() {
            return Err("This ticket has no project (Dự án); set it in PMS first.".into());
        }
        let today = dates::today();
        let title = js::trim(title);
        let name = if !title.is_empty() {
            title.to_string()
        } else if !get("ticket_title").is_empty() {
            get("ticket_title")
        } else {
            format!("Ticket {}", values.get("ticket_no").map_or("undefined", String::as_str))
        };
        let created = pms
            .open_api(
                "create",
                &[("module", "ProjectTask".into())],
                Some(json!({
                    "module": "ProjectTask",
                    "data": {
                        "projecttaskname": name,
                        "projectid": project_id,
                        "projecttasktype": task_type,
                        "projecttaskpriority": task_priority_for_ticket(&get("ticketpriorities")),
                        "projecttaskstatus": "In Progress",
                        "projecttaskprogress": "0%",
                        "related_ticket": ticket_id,
                        "assigned_user_id": format!("Users:{}", pms.user_id()),
                        "start_date_plan": today,
                        "end_date_plan": end_date,
                        "description": linked_task_description(&values, html_to_text),
                    },
                })),
            )
            .await?;
        Ok(Created::Id(saved_record_id(&created)))
    }

    /// `/pms task create --ticket`: a new task under the ticket, e.g. to log time on it.
    pub async fn create_ticket_task(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let ticket_id = args::id(map.get("ticketId"), "ticketId")?;
        let title = args::string(map.get("title"), "title", 0, 255)?;
        let task_type = args::nullable_string(map.get("taskType"), "taskType", 1, 100)?;
        let pms = self.connected_client().await?;
        let rec = self.retrieve_ticket(&pms, &ticket_id).await?;
        let values = ticket_values(&rec);
        let doneline = js::trim(values.get("expected_doneline").map_or("", String::as_str)).to_string();
        let end_date = if doneline.is_empty() { dates::add_days(&dates::today(), 1) } else { doneline };
        match self.create_linked_task(&pms, &ticket_id, &rec, &title, task_type.as_deref(), &end_date).await? {
            Created::NeedsType(choices) => Ok(choices),
            Created::Id(id) if id.is_empty() => Err("PMS did not return the new task id.".into()),
            Created::Id(id) => Ok(json!({ "needs": null, "taskId": id })),
        }
    }
}
