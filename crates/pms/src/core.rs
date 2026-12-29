//! Connection state and record reads (`pms-service.ts`, `pms-ticket-detail.ts`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::account::{AccountSources, parse_account};
use crate::args::{self, Res};
use crate::client::{PmsClient, retrieved, success_of};
use crate::js::{self, Record};
use crate::records::{self, field, field_in, field_of, record, to_item, to_status_options};

pub const KINDS: [&str; 2] = ["ticket", "task"];
const PAGE_SIZE: usize = 30;

pub fn status_field(kind: &str) -> &'static str {
    if kind == "ticket" { "ticketstatus" } else { "projecttaskstatus" }
}

const TICKET_SECTION_FIELDS: [(&str, &str); 5] = [
    ("description", "description"),
    ("steps", "steps_to_reproduce"),
    ("expected", "expected_result"),
    ("actual", "actual_result"),
    ("solution", "solution"),
];
const TASK_SECTION_FIELDS: [(&str, &str); 1] = [("description", "description")];

/// Ticket fields the detail drawer edits in place (`PMS_TICKET_EDIT_FIELDS`), by input kind.
const TICKET_PICKLIST_FIELDS: [&str; 9] = [
    "ticketcategories",
    "helpdesk_project_type",
    "helpdesk_subcategory",
    "ticketpriorities",
    "importance_level",
    "ticketseverities",
    "helpdesk_bug_type",
    "helpdesk_customer_group",
    "helpdesk_source",
];
const TICKET_LINE_FIELDS: [&str; 2] = ["ticket_title", "expected_date"];
const TICKET_REFERENCE_FIELDS: [&str; 7] = [
    "related_project",
    "related_cpinstance",
    "parent_id",
    "contact_id",
    "reception_user_id",
    "verification_user_id",
    "processing_user_id",
];

static TICKET_NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#?(\d+)$").unwrap());
static OWNER_EMAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*\([^)]*@[^)]*\)\s*$").unwrap());

/// Everything the TS keeps in module-level variables.
pub struct Pms {
    pub sources: AccountSources,
    pub data_dir: PathBuf,
    client: tokio::sync::Mutex<Option<Arc<PmsClient>>>,
    picklists: Mutex<HashMap<String, Vec<Value>>>,
    /// `pms-ticket-detail.ts` caches every user's name once per process.
    user_names: Mutex<Option<HashMap<String, String>>>,
    pub report_writer: crate::report_ai::WriterState,
}

pub fn kind_arg(value: Option<&Value>, path: &str) -> Res<String> {
    args::one_of(value, path, &KINDS)
}

impl Pms {
    pub fn new(sources: AccountSources, data_dir: PathBuf, report_writer: crate::report_ai::WriterState) -> Self {
        Self {
            sources,
            data_dir,
            client: tokio::sync::Mutex::new(None),
            picklists: Mutex::new(HashMap::new()),
            user_names: Mutex::new(None),
            report_writer,
        }
    }

    pub async fn connected_client(&self) -> Res<Arc<PmsClient>> {
        let client = {
            let mut slot = self.client.lock().await;
            if slot.is_none() {
                let account = self
                    .sources
                    .load()
                    .await?
                    .ok_or("PMS is not connected. Connect it in Settings → Integrations.")?;
                *slot = Some(Arc::new(PmsClient::new(account)));
            }
            slot.clone().expect("client set above")
        };
        if client.user().is_none() {
            client.login().await?;
        }
        Ok(client)
    }

    fn connected_status(pms: &PmsClient) -> Value {
        let user = pms.user();
        json!({
            "state": "connected",
            "baseUrl": pms.account.base_url,
            "username": pms.account.username,
            "userId": user.as_ref().map(|u| u.id.clone()).unwrap_or_default(),
            "userName": user.map_or_else(|| pms.account.username.clone(), |u| u.name),
        })
    }

    pub async fn status(&self) -> Value {
        let account = match self.sources.load().await {
            Ok(account) => account,
            Err(message) => {
                return json!({ "state": "error", "baseUrl": "", "username": "", "message": message });
            }
        };
        let Some(account) = account else {
            let found = self.sources.read_skill_config().await.is_some();
            return json!({ "state": "not-configured", "skillConfigFound": found });
        };
        match self.connected_client().await {
            Ok(pms) => Self::connected_status(&pms),
            Err(message) => json!({
                "state": "error",
                "baseUrl": account.base_url,
                "username": account.username,
                "message": message,
            }),
        }
    }

    /// Saves only credentials that pass both logins, so a typo never replaces a working account.
    pub async fn connect(&self, input: Option<&Value>) -> Res<Value> {
        let candidate = Arc::new(PmsClient::new(parse_account(input)?));
        candidate.login().await?;
        candidate.open_api("me", &[], None).await?;
        self.sources.save(&candidate.account).await?;
        *self.client.lock().await = Some(candidate.clone());
        self.picklists.lock().unwrap().clear();
        Ok(Self::connected_status(&candidate))
    }

    pub async fn connect_from_skill_config(&self) -> Res<Value> {
        let config = self
            .sources
            .read_skill_config()
            .await
            .ok_or("No /pms skill config found at ~/.omp/skills/pms/config.json.")?;
        self.connect(Some(&config)).await
    }

    pub async fn disconnect(&self) -> Res<Value> {
        self.sources.clear().await?;
        *self.client.lock().await = None;
        self.picklists.lock().unwrap().clear();
        Ok(self.status().await)
    }

    pub async fn picklist(&self, module: &str, field_name: &str) -> Res<Vec<Value>> {
        let key = format!("{module}.{field_name}");
        if let Some(cached) = self.picklists.lock().unwrap().get(&key) {
            return Ok(cached.clone());
        }
        let pms = self.connected_client().await?;
        let payload = pms.open_api("metadata", &[("module", module.to_string())], None).await?;
        let metadata = js::present(payload.get("metadata"));
        let picklists = js::present(js::get(metadata, "picklist_options"));
        let options = to_status_options(js::get(picklists, field_name));
        self.picklists.lock().unwrap().insert(key, options.clone());
        Ok(options)
    }

    /// `picklist(..).catch(() => [])`.
    pub async fn picklist_or_empty(&self, module: &str, field_name: &str) -> Vec<Value> {
        self.picklist(module, field_name).await.unwrap_or_default()
    }

    pub async fn status_options(&self, kind: Option<&Value>) -> Res<Value> {
        let kind = kind_arg(kind, "")?;
        Ok(Value::Array(self.picklist(records::module_of(&kind), status_field(&kind)).await?))
    }

    pub async fn log_time_categories(&self) -> Res<Value> {
        Ok(Value::Array(self.picklist("CPTimeSheets", "cptimesheets_task").await?))
    }

    pub async fn list(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let kind = kind_arg(map.get("kind"), "kind")?;
        let status = args::nullable_string(map.get("status"), "status", 0, 100)?;
        let search = args::string(map.get("search"), "search", 0, 200)?;
        let offset = args::int(map.get("offset"), "offset", 0)?;
        let owner_id = args::optional(map.get("ownerId"), |v| args::id_or_all(v, "ownerId"))?;
        let project_id = args::optional(map.get("projectId"), |v| args::id(v, "projectId"))?;
        let pms = self.connected_client().await?;
        // main_owner_id is the person responsible; assigned_user_id may hold a multi-owner group.
        let owner = owner_id.unwrap_or_else(|| pms.user_id());
        let mut filters: Vec<Value> = if owner == "all" {
            Vec::new()
        } else {
            vec![json!({ "name": "main_owner_id", "value": owner, "operator": "e" })]
        };
        if let Some(status) = status.filter(|s| !s.is_empty()) {
            filters.push(json!({ "name": status_field(&kind), "value": status, "operator": "e" }));
        }
        if let Some(project_id) = project_id {
            filters.push(self.project_filter(&pms, &kind, &project_id).await?);
        }
        let search = js::trim(&search);
        if !search.is_empty() {
            let number = if kind == "ticket" { TICKET_NUMBER.captures(search) } else { None };
            filters.push(match number {
                Some(caps) => json!({ "name": "ticket_no", "value": format!("#{}", &caps[1]), "operator": "e" }),
                None => json!({
                    "name": if kind == "ticket" { "ticket_title" } else { "projecttaskname" },
                    "value": search,
                    "operator": "c",
                }),
            });
        }
        let data = pms
            .cloud_work(json!({
                "RequestAction": if kind == "ticket" { "getListTicket" } else { "getListProjectTask" },
                "Params": { "filters": filters, "paging": { "offset": offset, "max_rows": PAGE_SIZE } },
            }))
            .await?;
        let rows = js::array(data.get("entry_list"));
        let paging = js::present(data.get("paging"));
        let next_offset = js::to_number(Some(&Value::String(field_in(paging, "next_offset"))));
        let total = js::num_or_zero(Some(&Value::String(field_in(paging, "total_count"))));
        Ok(json!({
            "items": rows.iter().map(|row| to_item(&pms.account.base_url, &kind, record(Some(row)))).collect::<Vec<_>>(),
            "total": if total == 0.0 { js::num(rows.len() as f64) } else { js::num(total) },
            "nextOffset": if rows.len() == PAGE_SIZE && next_offset > offset as f64 { js::num(next_offset) } else { Value::Null },
        }))
    }

    /// CloudWORK filters tasks on the project id, but tickets only on the project name.
    async fn project_filter(&self, pms: &PmsClient, kind: &str, project_id: &str) -> Res<Value> {
        if kind == "task" {
            return Ok(json!({ "name": "projectid", "value": project_id, "operator": "e" }));
        }
        let project = pms
            .open_api("retrieve", &[("module", "Project".into()), ("record", project_id.into())], None)
            .await?;
        let name = field_in(js::present(project.get("data")), "projectname");
        if name.is_empty() {
            return Err(format!("PMS project {project_id} was not found or you cannot view it."));
        }
        Ok(json!({ "name": "related_project", "value": name, "operator": "e" }))
    }

    async fn next_statuses(&self, pms: &PmsClient, kind: &str, current: &str) -> Res<Vec<Value>> {
        let options = if kind == "task" {
            self.picklist("ProjectTask", "projecttaskstatus").await?
        } else {
            // The server lists only the moves its ticket workflow allows from `current`.
            let data = pms
                .cloud_work(json!({
                    "RequestAction": "getEnumListTicketStatus",
                    "Params": { "ticketstatus": current },
                }))
                .await?;
            to_status_options(data.get("data"))
        };
        Ok(options.into_iter().filter(|o| o["value"] != current).collect())
    }

    pub async fn get_item(&self, kind: &str, id: &str) -> Res<Value> {
        let pms = self.connected_client().await?;
        let data = pms
            .cloud_work(json!({
                "RequestAction": if kind == "ticket" { "retrieveTicket" } else { "retrieveProjectTask" },
                "Params": { "id": js::num(js::string_to_number(id)) },
            }))
            .await?;
        let record_map = retrieved(&data);
        if success_of(&data) == "0" || field(&record_map, status_field(kind)).is_empty() {
            return Err(format!("PMS {kind} {id} was not found or you cannot view it."));
        }
        let mut with_id = record_map.clone();
        with_id.insert("id".into(), json!(id));
        let mut item = to_item(&pms.account.base_url, kind, &with_id);
        let status = item["status"].as_str().unwrap_or_default().to_string();
        let sections: Vec<Value> = (if kind == "ticket" { &TICKET_SECTION_FIELDS[..] } else { &TASK_SECTION_FIELDS[..] })
            .iter()
            .filter_map(|(key, name)| {
                let text = records::html_to_text(&field(&record_map, name));
                (!text.is_empty()).then(|| json!({ "key": key, "text": text }))
            })
            .collect();
        let (next, ticket) = tokio::try_join!(self.next_statuses(&pms, kind, &status), async {
            if kind == "ticket" { self.ticket_extras(&pms, &record_map).await.map(Some) } else { Ok(None) }
        })?;
        let map = item.as_object_mut().expect("item object");
        map.insert("id".into(), json!(id));
        map.insert("sections".into(), Value::Array(sections));
        map.insert(
            "category".into(),
            json!(field(&record_map, if kind == "ticket" { "ticketcategories" } else { "projecttasktype" })),
        );
        map.insert("createdTime".into(), json!(field(&record_map, "createdtime")));
        map.insert("nextStatuses".into(), Value::Array(next));
        map.insert("ticket".into(), ticket.unwrap_or(Value::Null));
        Ok(item)
    }

    pub async fn get_item_input(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let kind = kind_arg(map.get("kind"), "kind")?;
        let id = args::id(map.get("id"), "id")?;
        self.get_item(&kind, &id).await
    }

    pub async fn set_status(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        args::one_of(map.get("kind"), "kind", &["task"])?;
        let id = args::id(map.get("id"), "id")?;
        let status = args::string(map.get("status"), "status", 1, 100)?;
        let pms = self.connected_client().await?;
        let mut data = records::task_status_fields(&status, &crate::dates::today());
        data.insert("record".into(), json!(id));
        pms.open_api(
            "update",
            &[("module", "ProjectTask".into())],
            Some(json!({ "module": "ProjectTask", "record": id, "data": data })),
        )
        .await?;
        self.get_item("task", &id).await
    }

    // ---------- ticket detail extras ----------

    async fn person_name(&self, names: &HashMap<String, String>, id: &str) -> Res<Option<String>> {
        if id.is_empty() || id == "0" {
            return Ok(None);
        }
        if let Some(known) = names.get(id).filter(|n| !n.is_empty()) {
            return Ok(Some(known.clone()));
        }
        let cached = self.user_names.lock().unwrap().clone();
        let all = match cached {
            Some(all) => all,
            None => {
                let users = self.users().await?;
                let all: HashMap<String, String> = users
                    .iter()
                    .map(|u| (field_of(u.get("id")), field_of(u.get("name"))))
                    .collect();
                self.user_names.lock().unwrap().get_or_insert(all).clone()
            }
        };
        Ok(all.get(id).cloned())
    }

    /// Label of a reference id through OpenAPI retrieve; `None` when unset or not visible.
    async fn reference_label(&self, pms: &PmsClient, module: &str, id: &str) -> Option<String> {
        if id.is_empty() || id == "0" {
            return None;
        }
        let payload = pms
            .open_api("retrieve", &[("module", module.into()), ("record", id.into())], None)
            .await
            .ok()?;
        let label = field_in(js::present(payload.get("data")), "label");
        (!label.is_empty()).then_some(label)
    }

    /// What the PMS status modal shows besides the description.
    async fn ticket_extras(&self, pms: &PmsClient, rec: &Record) -> Res<Value> {
        let names = owner_names(rec);
        let option_lists = futures::future::try_join_all(
            TICKET_PICKLIST_FIELDS.iter().map(|f| self.picklist("HelpDesk", f)),
        )
        .await?;
        let ids = [
            "related_cpinstance",
            "contact_id",
            "reception_user_id",
            "verification_user_id",
            "processing_user_id",
        ]
        .map(|key| field(rec, key));
        let (install, contact, reception, verification, processing) = tokio::join!(
            self.reference_label(pms, "CPInstance", &ids[0]),
            self.reference_label(pms, "Contacts", &ids[1]),
            self.person_name(&names, &ids[2]),
            self.person_name(&names, &ids[3]),
            self.person_name(&names, &ids[4]),
        );
        let (reception, verification, processing) = (reception?, verification?, processing?);
        let followers: Vec<Value> = js::array(rec.get("follower"))
            .iter()
            .filter_map(|entry| {
                let id = field_in(Some(entry), "id");
                let name = names.get(id.strip_prefix("Users:").unwrap_or(&id)).cloned().unwrap_or_default();
                (!name.is_empty()).then_some(Value::String(name))
            })
            .collect();
        let mut values: Map<String, Value> = TICKET_PICKLIST_FIELDS
            .iter()
            .chain(&TICKET_LINE_FIELDS)
            .map(|f| ((*f).to_string(), json!(field(rec, f))))
            .collect();
        for name in TICKET_REFERENCE_FIELDS {
            let id = field(rec, name);
            values.insert(name.into(), json!(if id == "0" { "" } else { &id }));
        }
        let mut formatted = Vec::new();
        for (_, name) in TICKET_SECTION_FIELDS {
            let (text, has_format) = records::editable_text(&field(rec, name));
            values.insert(name.into(), json!(text));
            if has_format {
                formatted.push(name);
            }
        }
        let options: Map<String, Value> = TICKET_PICKLIST_FIELDS
            .iter()
            .zip(option_lists)
            .map(|(f, list)| ((*f).to_string(), Value::Array(list)))
            .collect();
        let parent = field(rec, "parent_name");
        Ok(json!({
            "values": values,
            "options": options,
            "formatted": formatted,
            "install": install,
            "account": if parent.is_empty() { Value::Null } else { Value::String(parent) },
            "contact": contact,
            "reception": reception,
            "verification": verification,
            "processing": processing,
            "followers": followers,
            "images": images(rec),
            "steps": steps(rec),
        }))
    }
}

/// `[{id:"Users:1001", name:"Bùi Văn Mẫu (mau.bui@…)"}]` → id → name without the email.
fn owner_names(rec: &Record) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for key in ["assigned_owners", "follower"] {
        for entry in js::array(rec.get(key)) {
            let id = field_in(Some(entry), "id");
            let id = id.strip_prefix("Users:").unwrap_or(&id).to_string();
            let name = OWNER_EMAIL.replace(&field_in(Some(entry), "name"), "").into_owned();
            if !id.is_empty() && !name.is_empty() {
                names.insert(id, name);
            }
        }
    }
    names
}

fn images(rec: &Record) -> Vec<Value> {
    js::array(rec.get("imagename"))
        .iter()
        .map(|entry| (field_in(Some(entry), "name"), field_in(Some(entry), "path")))
        .filter(|(_, url)| url.starts_with("https://"))
        .map(|(name, url)| json!({ "name": name, "url": url }))
        .collect()
}

fn steps(rec: &Record) -> Value {
    let raw = rec.get("progress_data");
    if !js::truthy(raw) || !js::is_object_like(raw) {
        return json!({});
    }
    let mut out = Map::new();
    for (status, node) in js::entries(raw) {
        let state = field_in(Some(node), "state");
        out.insert(
            status,
            json!({
                "state": if state == "finished" || state == "in_progress" { state } else { "not_yet".into() },
                "by": field_in(Some(node), "updated_by"),
                "at": field_in(Some(node), "started_time"),
            }),
        );
    }
    Value::Object(out)
}
