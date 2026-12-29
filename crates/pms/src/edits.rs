//! Record creates/updates/deletes, projects and field metadata (`pms-record-edits.ts`), comments
//! (`pms-comments.ts`) and ticket image downloads (`pms-attachments.ts`).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::args::{self, Res};
use crate::client::form_set;
use crate::core::Pms;
use crate::dates;
use crate::js;
use crate::records::{
    field, field_in, html_to_text, record, record_url, saved_record_id, strip_ws_prefix, task_save_fields,
    to_status_options,
};
use crate::ticket_rules::{ASSIGNMENT_USER_FIELDS, sync_owners};

static FIELD_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9_]+$").unwrap());
static PAREN_SUFFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\([^)]*\)\s*$").unwrap());
static UNSAFE_FILE_CHARS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^A-Za-z0-9_.-]+").unwrap());
const PROJECT_PAGE_SIZE: i64 = 30;
/// Ticket reference field, its module, the field searched by name, the field that explains a match.
const TICKET_REFERENCES: [(&str, &str, &str, &str); 4] = [
    ("related_project", "Project", "projectname", "projectstatus"),
    ("related_cpinstance", "CPInstance", "name", "related_account_label"),
    ("parent_id", "Accounts", "accountname", "phone"),
    ("contact_id", "Contacts", "full_name", "account_id_label"),
];
const FIELD_KINDS: [&str; 4] = ["ticket", "task", "logtime", "project"];

fn edit_module(kind: &str) -> &'static str {
    match kind {
        "ticket" => "HelpDesk",
        "task" => "ProjectTask",
        "logtime" => "CPTimeSheets",
        _ => "Project",
    }
}

fn fields_arg(value: Option<&Value>) -> Res<Map<String, Value>> {
    args::string_record(value, "fields", &FIELD_KEY, 20_000)
}

fn require_id(id: String, what: &str) -> Res<String> {
    if id.is_empty() { Err(format!("PMS did not return the new {what} id.")) } else { Ok(id) }
}

fn text_of(map: &Map<String, Value>, key: &str) -> String {
    map.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// `[{id:"Users:1002", name:"Lê Thị Mẫu (mau.le@…)"}]` → the name without the email.
fn author_of(comment: &Value) -> String {
    let owners = js::array(js::get(Some(comment), "assigned_owners"));
    let name = owners.first().map(|o| field_in(Some(o), "name")).unwrap_or_default();
    let name = PAREN_SUFFIX.replace(&name, "").into_owned();
    if name.is_empty() { field_in(Some(comment), "userid") } else { name }
}

fn files_of(comment: &Value) -> Vec<Value> {
    js::array(js::get(Some(comment), "file"))
        .iter()
        .filter(|file| js::is_object_like(Some(file)))
        .map(|file| (field_in(Some(file), "name"), field_in(Some(file), "path")))
        .filter(|(_, url)| url.starts_with("https://"))
        .map(|(name, url)| json!({ "name": name, "url": url }))
        .collect()
}

fn to_comment(comment: &Value) -> Value {
    json!({
        "id": field_in(Some(comment), "modcommentsid"),
        "author": author_of(comment),
        "createdTime": field_in(Some(comment), "createdtime"),
        "text": html_to_text(&field_in(Some(comment), "commentcontent")),
        "files": files_of(comment),
        "replies": js::array(js::get(Some(comment), "child_comment_list")).iter().map(to_comment).collect::<Vec<_>>(),
    })
}

/// JS `decodeURIComponent` of a URL path segment; malformed escapes fail like the TS does.
fn decode_uri_component(text: &str) -> Res<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3).ok_or("URI malformed")?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| "URI malformed")?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "URI malformed".to_string())
}

impl Pms {
    /// A new HelpDesk ticket; one naming Người tiếp nhận / xác minh / xử lý goes through the web
    /// SaveAjax, which takes user references (and Assigned To) that OpenAPI rejects.
    pub async fn create_ticket(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let fields = fields_arg(map.get("fields"))?;
        if js::trim(&text_of(&fields, "ticket_title")).is_empty() {
            return Err("A ticket needs a title (ticket_title).".into());
        }
        let pms = self.connected_client().await?;
        let mut data = fields.clone();
        for f in ASSIGNMENT_USER_FIELDS {
            let value = text_of(&data, f);
            if !value.is_empty() {
                let trimmed = js::trim(&value);
                data.insert(f.into(), json!(trimmed.strip_prefix("Users:").unwrap_or(trimmed)));
            }
        }
        let id = if ASSIGNMENT_USER_FIELDS.iter().any(|f| !text_of(&data, f).is_empty()) {
            sync_owners(&Default::default(), &[], &mut data);
            let mut form = vec![
                ("module".to_string(), "HelpDesk".to_string()),
                ("action".to_string(), "SaveAjax".to_string()),
                ("record".to_string(), String::new()),
            ];
            for (k, v) in &data {
                form_set(&mut form, k, v.as_str().unwrap_or_default().to_string());
            }
            let result = pms.web_action(form).await?;
            field_in(Some(&result), "_recordId")
        } else {
            let created = pms
                .open_api(
                    "create",
                    &[("module", "HelpDesk".into())],
                    Some(json!({ "module": "HelpDesk", "data": data })),
                )
                .await?;
            saved_record_id(&created)
        };
        let id = require_id(id, "ticket")?;
        let url = record_url(&pms.account.base_url, "ticket", &id);
        Ok(json!({ "id": id, "url": url }))
    }

    /// A ProjectTask under a project, mine and Open unless the fields say otherwise.
    pub async fn create_task(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let project_id = args::id(map.get("projectId"), "projectId")?;
        let fields = fields_arg(map.get("fields"))?;
        if js::trim(&text_of(&fields, "projecttaskname")).is_empty() {
            return Err("A task needs a name (projecttaskname).".into());
        }
        if text_of(&fields, "projecttasktype").is_empty() {
            let options = self.picklist("ProjectTask", "projecttasktype").await?;
            return Ok(json!({ "needs": "taskType", "options": options }));
        }
        let pms = self.connected_client().await?;
        let mut base = Map::new();
        base.insert("projecttaskstatus".into(), json!("Open"));
        base.insert("projecttaskpriority".into(), json!("normal"));
        base.insert("projecttaskprogress".into(), json!("0%"));
        base.insert("assigned_user_id".into(), json!(format!("Users:{}", pms.user_id())));
        for (k, v) in fields {
            base.insert(k, v);
        }
        let mut data = task_save_fields(&base, &dates::today());
        data.insert("projectid".into(), json!(project_id));
        let created = pms
            .open_api(
                "create",
                &[("module", "ProjectTask".into())],
                Some(json!({ "module": "ProjectTask", "data": data })),
            )
            .await?;
        Ok(json!({ "needs": null, "taskId": require_id(saved_record_id(&created), "task")? }))
    }

    pub async fn update_task(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let id = args::id(map.get("id"), "id")?;
        let fields = fields_arg(map.get("fields"))?;
        if fields.is_empty() {
            return Err("Nothing to change on the task.".into());
        }
        let pms = self.connected_client().await?;
        let mut data = task_save_fields(&fields, &dates::today());
        data.insert("record".into(), json!(id));
        pms.open_api(
            "update",
            &[("module", "ProjectTask".into())],
            Some(json!({ "module": "ProjectTask", "record": id, "data": data })),
        )
        .await?;
        self.get_item("task", &id).await
    }

    pub async fn delete_record(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let kind = args::one_of(map.get("kind"), "kind", &["ticket", "task"])?;
        let id = args::id(map.get("id"), "id")?;
        let pms = self.connected_client().await?;
        let module = edit_module(&kind);
        pms.open_api("delete", &[("module", module.into())], Some(json!({ "module": module, "record": id })))
            .await?;
        Ok(json!({ "id": id }))
    }

    /// Projects by name (accents matter: "Đà Thử" matches, "Da Thu" does not).
    pub async fn projects(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let search = args::string(map.get("search"), "search", 0, 200)?;
        let status = args::nullable_string(map.get("status"), "status", 0, 100)?;
        let offset = args::int(map.get("offset"), "offset", 0)?;
        let pms = self.connected_client().await?;
        let mut filters = Vec::new();
        let search = js::trim(&search);
        if !search.is_empty() {
            filters.push(json!({ "name": "projectname", "value": search, "operator": "c" }));
        }
        if let Some(status) = status.filter(|s| !s.is_empty()) {
            filters.push(json!({ "name": "projectstatus", "value": status, "operator": "e" }));
        }
        let payload = pms
            .open_api(
                "list",
                &[
                    ("module", "Project".into()),
                    ("filters", Value::Array(filters).to_string()),
                    ("offset", offset.to_string()),
                    ("max_rows", PROJECT_PAGE_SIZE.to_string()),
                    ("sort_column", "modifiedtime".into()),
                    ("sort_order", "DESC".into()),
                ],
                None,
            )
            .await?;
        let rows = js::array(payload.get("entry_list"));
        let projects: Vec<Value> = rows
            .iter()
            .map(|row| {
                let rec = record(Some(row));
                let id = strip_ws_prefix(&field(rec, "id"));
                let url = format!("{}/index.php?module=Project&view=Detail&record={id}", pms.account.base_url);
                json!({
                    "id": id,
                    "name": field(rec, "projectname"),
                    "status": field(rec, "projectstatus"),
                    "url": url,
                })
            })
            .collect();
        Ok(json!({
            "projects": projects,
            "nextOffset": if rows.len() as i64 == PROJECT_PAGE_SIZE { json!(offset + PROJECT_PAGE_SIZE) } else { Value::Null },
        }))
    }

    /// Records a ticket reference field can point to, newest change first; `detail` tells apart
    /// records of the same name.
    pub async fn ticket_references(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let fields = TICKET_REFERENCES.map(|(name, ..)| name);
        let wanted = args::one_of(map.get("field"), "field", &fields)?;
        let search = args::string(map.get("search"), "search", 0, 200)?;
        let (_, module, name_field, detail_field) =
            TICKET_REFERENCES.into_iter().find(|(name, ..)| *name == wanted).expect("checked above");
        let search = js::trim(&search);
        let filters = if search.is_empty() {
            json!([])
        } else {
            json!([{ "name": name_field, "value": search, "operator": "c" }])
        };
        let pms = self.connected_client().await?;
        let payload = pms
            .open_api(
                "list",
                &[
                    ("module", module.into()),
                    ("filters", filters.to_string()),
                    ("offset", "0".into()),
                    ("max_rows", PROJECT_PAGE_SIZE.to_string()),
                    ("sort_column", "modifiedtime".into()),
                    ("sort_order", "DESC".into()),
                ],
                None,
            )
            .await?;
        let records = js::array(payload.get("entry_list")).iter().filter_map(|row| {
            let rec = record(Some(row));
            let name = [name_field, "label"].map(|key| field(rec, key)).into_iter().find(|n| !n.is_empty())?;
            Some(json!({
                "id": strip_ws_prefix(&field(rec, "id")),
                "name": name,
                "detail": field(rec, detail_field),
            }))
        });
        Ok(Value::Array(records.collect()))
    }

    /// Field names, labels, types and picklist values of a module, from PMS metadata.
    pub async fn fields(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let kind = args::one_of(map.get("kind"), "kind", &FIELD_KINDS)?;
        let wanted = args::nullable_string(map.get("field"), "field", 0, 100)?.filter(|f| !f.is_empty());
        let pms = self.connected_client().await?;
        let module = edit_module(&kind);
        let payload = pms.open_api("metadata", &[("module", module.into())], None).await?;
        let metadata = js::present(payload.get("metadata"));
        let field_list = js::present(js::get(metadata, "field_list"));
        let options = js::present(js::get(metadata, "picklist_options"));
        let names: Vec<String> = match &wanted {
            Some(name) => {
                if !js::truthy(js::get(field_list, name)) {
                    return Err(format!("{module} has no field \"{name}\"."));
                }
                vec![name.clone()]
            }
            None => js::entries(field_list).into_iter().map(|(k, _)| k).collect(),
        };
        Ok(Value::Array(
            names
                .iter()
                .map(|name| {
                    let raw = js::get(field_list, name);
                    let label = [field_in(raw, "label_display"), field_in(raw, "label_en")]
                        .into_iter()
                        .find(|l| !l.is_empty())
                        .unwrap_or_else(|| name.clone());
                    json!({
                        "name": name,
                        "label": label,
                        "type": field_in(raw, "field_type"),
                        "required": field_in(raw, "required") == "1",
                        "readonly": field_in(raw, "readonly") == "1",
                        "options": to_status_options(js::get(options, name)),
                    })
                })
                .collect(),
        ))
    }

    /// Every comment on a ticket or task with its replies, oldest page first as PMS lists them.
    pub async fn comments(&self, input: Option<&Value>) -> Res<Value> {
        let id = args::id(input, "")?;
        self.comments_of(&id).await
    }

    async fn comments_of(&self, id: &str) -> Res<Value> {
        let pms = self.connected_client().await?;
        let mut comments = Vec::new();
        let mut offset = 0;
        loop {
            let data = pms
                .cloud_work(json!({
                    "RequestAction": "getRelatedListCommentById",
                    "Params": { "id": js::num(js::string_to_number(id)), "paging": { "offset": offset, "max_rows": 50 } },
                }))
                .await?;
            let rows = js::array(data.get("entry_list"));
            comments.extend(rows.iter().map(to_comment));
            let total = js::string_to_number(&field_in(js::present(data.get("paging")), "total_count"));
            if rows.len() < 50 || !((comments.len() as f64) < total) {
                return Ok(Value::Array(comments));
            }
            offset += 50;
        }
    }

    /// Posts plain text as the connected user; line breaks survive as `<br>`.
    pub async fn add_comment(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let id = args::id(map.get("id"), "id")?;
        let text = args::trimmed(map.get("text"), "text", 1, 20_000)?;
        let parent = args::optional(map.get("parentId"), |v| args::id(v, "parentId"))?;
        let pms = self.connected_client().await?;
        let content = text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace("\r\n", "<br>")
            .replace('\n', "<br>");
        let user = pms.user().map(|u| js::num(js::string_to_number(&u.id))).unwrap_or(Value::Null);
        let data = pms
            .cloud_work(json!({
                "RequestAction": "create",
                "Module": "ModComments",
                "Data": {
                    "commentcontent": content,
                    "related_to": js::num(js::string_to_number(&id)),
                    "parent_comments": parent.map_or(json!(0), |p| js::num(js::string_to_number(&p))),
                    "assigned_user_id": user,
                },
            }))
            .await?;
        if crate::client::success_of(&data) == "0" {
            let message = field(&data, "message");
            return Err(format!(
                "PMS rejected the comment: {}",
                if message.is_empty() { "unknown error" } else { &message }
            ));
        }
        self.comments_of(&id).await
    }

    /// Saves a ticket's images under the OS temp dir so agents can open them as local files; `name`
    /// keeps only images whose name contains it (case-insensitive).
    pub async fn download_images(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let id = args::id(map.get("id"), "id")?;
        let name = args::optional(map.get("name"), |v| args::string(v, "name", 0, 200))?;
        let detail = self.get_item("ticket", &id).await?;
        let wanted = name.unwrap_or_default().to_lowercase();
        let images: Vec<(String, String)> = js::array(js::get(js::get(Some(&detail), "ticket"), "images"))
            .iter()
            .map(|image| (field_in(Some(image), "name"), field_in(Some(image), "url")))
            .filter(|(name, _)| name.to_lowercase().contains(&wanted))
            .collect();
        let dir = std::env::temp_dir().join("zerux-pms").join(format!("ticket-{id}"));
        tokio::fs::create_dir_all(&dir).await.map_err(|e| e.to_string())?;
        let pms = self.connected_client().await?;
        let saved = futures::future::try_join_all(images.iter().enumerate().map(|(index, (name, url))| {
            let dir = dir.clone();
            let pms = pms.clone();
            async move {
                let (status, bytes) = pms.download(url).await?;
                if !(200..300).contains(&status) {
                    return Err(format!("Downloading {name} failed: HTTP {status}"));
                }
                let parsed = url::Url::parse(url).map_err(|_| "Invalid URL".to_string())?;
                let last = parsed.path().rsplit('/').next().unwrap_or_default();
                let base = decode_uri_component(last)?;
                let safe = UNSAFE_FILE_CHARS.replace_all(&base, "_").into_owned();
                let file = format!("{}-{}", index + 1, if safe.is_empty() { "image".into() } else { safe });
                let path = dir.join(file);
                tokio::fs::write(&path, bytes).await.map_err(|e| e.to_string())?;
                Ok(json!({ "name": name, "url": url, "path": path.to_string_lossy() }))
            }
        }))
        .await?;
        Ok(Value::Array(saved))
    }
}
