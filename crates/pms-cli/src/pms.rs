//! `zerux pms ...`: each command becomes one PMS agent action, run in-process by `zerux_pms::Service`.

use std::io::Write;

use serde_json::{Map, Value, json};

use crate::cli::{
    BodyArg, CommentCommand, IdArg, LogtimeCommand, PmsArgs, PmsCommand, ProjectCommand, ReportCommand,
    StatusCommand, TaskCommand, TaskFieldArgs, TicketCommand,
};
use crate::flags::{self, CliError, Input, Res, optional};
use crate::format;

/// The PMS dashboard's page size, which `pms queue` asks for.
const QUEUE_PAGE_SIZE: u64 = 20;

type Formatter = Box<dyn Fn(&Value) -> String>;

/// One agent action, its argument, and how its result prints.
pub struct Call {
    pub action: &'static str,
    pub args: Option<Value>,
    pub format: Formatter,
    /// `zerux pms status`: exit 1 unless an account is connected.
    pub needs_connected: bool,
}

fn call(action: &'static str, args: Option<Value>, format: impl Fn(&Value) -> String + 'static) -> Call {
    Call { action, args, format: Box::new(format), needs_connected: false }
}

fn pretty(action: &'static str, args: Option<Value>) -> Call {
    call(action, args, format::pretty_json)
}

fn body(arg: &BodyArg, required: bool, input: &mut Input) -> Res<Option<String>> {
    flags::text_or_file(&arg.body, &arg.body_file, "body", required, input)
}

fn id(arg: &IdArg) -> Res<String> {
    flags::id(arg.value())
}

/// `recordFields`: `--fields-json`, then the named flags (`flag → field`), then the body as `description`.
fn record_fields(
    fields_json: &Option<String>,
    named: &[(&Option<String>, &str)],
    body_arg: &BodyArg,
    input: &mut Input,
) -> Res<Map<String, Value>> {
    let mut fields = flags::fields_json(fields_json)?;
    for (value, field) in named {
        if let Some(value) = optional(value) {
            fields.insert((*field).to_string(), Value::from(value));
        }
    }
    if let Some(description) = body(body_arg, false, input)? {
        fields.insert("description".into(), Value::from(description));
    }
    Ok(fields)
}

fn task_fields(task: &TaskFieldArgs, input: &mut Input) -> Res<Map<String, Value>> {
    let named = [
        (&task.name, "projecttaskname"),
        (&task.task_type, "projecttasktype"),
        (&task.status, "projecttaskstatus"),
        (&task.priority, "projecttaskpriority"),
        (&task.progress, "projecttaskprogress"),
        (&task.start_date, "startdate"),
        (&task.end_date, "enddate"),
        (&task.start_date_plan, "start_date_plan"),
        (&task.end_date_plan, "end_date_plan"),
    ];
    let mut fields = record_fields(&task.fields.fields_json, &named, &task.body, input)?;
    if let Some(assignee) = flags::optional_id(&task.assignee, "assignee")? {
        fields.insert("assigned_user_id".into(), Value::from(format!("Users:{assignee}")));
    }
    Ok(fields)
}

fn insert_some(map: &mut Map<String, Value>, key: &str, value: Option<impl Into<Value>>) {
    if let Some(value) = value {
        map.insert(key.into(), value.into());
    }
}

fn str_or_null(value: &Option<String>) -> Value {
    optional(value).map_or(Value::Null, Value::from)
}

fn delete(kind: &'static str, arg: &IdArg) -> Res<Call> {
    let args = json!({ "kind": kind, "id": id(arg)? });
    Ok(call("deleteRecord", Some(args), move |r| format!("Deleted {kind} {}.", format::js(r.get("id")))))
}

/// Turns a parsed command into its PMS call, checking every flag first as the source CLI does.
pub fn plan(command: &PmsCommand, input: &mut Input) -> Res<Call> {
    let today = input.today.to_string();
    Ok(match command {
        PmsCommand::Whoami => pretty("getStatus", None),
        PmsCommand::Status(status) => match &status.command {
            None => Call {
                action: "getStatus",
                args: None,
                format: Box::new(format::account_status),
                needs_connected: true,
            },
            Some(StatusCommand::Options { kind }) => {
                pretty("statusOptions", Some(Value::from(flags::kind(kind, "ticket")?)))
            }
        },
        PmsCommand::Show { id: arg, kind } => {
            let kind = flags::kind(kind, "ticket")?;
            call("getItem", Some(json!({ "kind": kind, "id": id(arg)? })), format::detail)
        }
        PmsCommand::List { kind, status, search, owner, project, offset } => {
            let project = flags::optional_id(project, "project")?;
            let mut args = Map::new();
            args.insert("kind".into(), flags::kind(kind, "ticket")?.into());
            args.insert("status".into(), str_or_null(status));
            args.insert("search".into(), optional(search).unwrap_or("").into());
            args.insert("offset".into(), flags::non_negative(offset, "offset")?.unwrap_or(0).into());
            insert_some(&mut args, "ownerId", optional(owner));
            insert_some(&mut args, "projectId", project);
            call("list", Some(Value::Object(args)), format::list)
        }
        PmsCommand::Queue { role, status, search, user, page } => {
            let role = optional(role).unwrap_or("all");
            let mut filters = Map::new();
            filters.insert("roles".into(), if role == "all" { json!([]) } else { json!([role]) });
            insert_some(&mut filters, "user", optional(user));
            for key in ["companies", "projectTypes", "projects", "departments"] {
                filters.insert(key.into(), json!([]));
            }
            let args = json!({
                "filters": filters,
                "layout": "list",
                "keyword": optional(search).unwrap_or(""),
                "status": optional(status).unwrap_or(""),
                "page": flags::positive(page, "page")?.unwrap_or(1),
                "quadrantPages": {},
                "pageSize": QUEUE_PAGE_SIZE,
            });
            call("queue", Some(args), format::queue)
        }
        PmsCommand::Comment { command } => match command {
            CommentCommand::List { id: arg } => call("comments", Some(Value::from(id(arg)?)), |comments| {
                let text = format::comments(comments);
                if text.is_empty() { "No comments.".into() } else { text }
            }),
            CommentCommand::Add { id: arg, body: body_arg, reply_to } => {
                let mut args = Map::new();
                args.insert("id".into(), id(arg)?.into());
                args.insert("text".into(), body(body_arg, true, input)?.unwrap_or_default().into());
                insert_some(&mut args, "parentId", optional(reply_to));
                call("addComment", Some(Value::Object(args)), format::comments)
            }
        },
        PmsCommand::Images { id: arg, name } => {
            let mut args = Map::new();
            args.insert("id".into(), id(arg)?.into());
            insert_some(&mut args, "name", optional(name));
            call("downloadImages", Some(Value::Object(args)), format::images)
        }
        PmsCommand::Users => call("users", None, format::users),
        PmsCommand::Ticket { command } => plan_ticket(command, input)?,
        PmsCommand::Task { command } => plan_task(command, input)?,
        PmsCommand::Project { command: ProjectCommand::List { search, status, offset } } => {
            let args = json!({
                "search": optional(search).unwrap_or(""),
                "status": str_or_null(status),
                "offset": flags::non_negative(offset, "offset")?.unwrap_or(0),
            });
            call("projects", Some(args), format::projects)
        }
        PmsCommand::Fields { kind, field } => {
            let args = json!({ "kind": optional(kind).unwrap_or("ticket"), "field": str_or_null(field) });
            call("fields", Some(args), format::fields)
        }
        PmsCommand::Logtime { command } => plan_logtime(command, input, today)?,
        PmsCommand::Report { command } => match command {
            ReportCommand::Preview { report_type, date } => {
                let args = json!({
                    "type": flags::required(report_type, "type")?,
                    "date": optional(date).unwrap_or(&today),
                });
                pretty("reportPreview", Some(args))
            }
            ReportCommand::Submit { report_type, date, name, body: body_arg, to, draft } => {
                let report_type = flags::required(report_type, "type")?;
                let name = flags::required(name, "name")?;
                let description = body(body_arg, true, input)?.unwrap_or_default();
                let recipients: Vec<&str> = to.iter().map(String::as_str).filter(|id| !id.is_empty()).collect();
                let args = json!({
                    "type": report_type,
                    "date": optional(date).unwrap_or(&today),
                    "name": name,
                    "description": description,
                    "recipientIds": recipients,
                    "draft": draft,
                });
                pretty("submitReport", Some(args))
            }
        },
    })
}

fn plan_ticket(command: &TicketCommand, input: &mut Input) -> Res<Call> {
    Ok(match command {
        TicketCommand::Create { title, project, category, priority, status, body: body_arg, fields } => {
            let named = [
                (title, "ticket_title"),
                (category, "ticketcategories"),
                (priority, "ticketpriorities"),
                (status, "ticketstatus"),
            ];
            let mut fields = record_fields(&fields.fields_json, &named, body_arg, input)?;
            if let Some(project) = flags::optional_id(project, "project")? {
                fields.insert("related_project".into(), project.into());
            }
            call("createTicket", Some(json!({ "fields": fields })), |ticket| {
                format!("Created ticket {}: {}", format::js(ticket.get("id")), format::js(ticket.get("url")))
            })
        }
        TicketCommand::Delete { id: arg } => delete("ticket", arg)?,
        TicketCommand::Options { field } => {
            pretty("ticketFieldOptions", Some(Value::from(flags::required(field, "field")?)))
        }
        TicketCommand::Tasks { id: arg } => pretty("ticketTasks", Some(Value::from(id(arg)?))),
        TicketCommand::Take { id: arg, task_type, no_task, fields } => {
            let args = json!({
                "ticketId": id(arg)?,
                "fields": flags::fields_json(&fields.fields_json)?,
                "taskType": str_or_null(task_type),
                "createTask": !no_task,
            });
            pretty("takeTicket", Some(args))
        }
        TicketCommand::Update { id: arg, status, fields } => {
            let args = json!({
                "ticketId": id(arg)?,
                "status": str_or_null(status),
                "fields": flags::fields_json(&fields.fields_json)?,
            });
            pretty("saveTicket", Some(args))
        }
        TicketCommand::Finish { id: arg, status, cause, cause_file, solution, solution_file, commit, fields } => {
            let ticket_id = id(arg)?;
            let status = flags::required(status, "status")?;
            let cause = flags::text_or_file(cause, cause_file, "cause", true, input)?.unwrap_or_default();
            let solution = flags::text_or_file(solution, solution_file, "solution", true, input)?.unwrap_or_default();
            let args = json!({
                "ticketId": ticket_id,
                "status": status,
                "cause": cause,
                "solution": solution,
                "gitCommit": optional(commit).unwrap_or(""),
                "fields": flags::fields_json(&fields.fields_json)?,
            });
            pretty("finishTicket", Some(args))
        }
        TicketCommand::AddTask { id: arg, title, task_type } => {
            let args = json!({
                "ticketId": id(arg)?,
                "title": optional(title).unwrap_or(""),
                "taskType": str_or_null(task_type),
            });
            pretty("createTicketTask", Some(args))
        }
    })
}

fn plan_task(command: &TaskCommand, input: &mut Input) -> Res<Call> {
    Ok(match command {
        TaskCommand::Create { project, task } => {
            let Some(project_id) = flags::optional_id(project, "project")? else {
                return Err(CliError::invalid("Missing --project (see zerux pms project list)"));
            };
            let args = json!({ "projectId": project_id, "fields": task_fields(task, input)? });
            call("createTask", Some(args), format::create_task)
        }
        TaskCommand::Update { id: arg, task } => {
            let args = json!({ "id": id(arg)?, "fields": task_fields(task, input)? });
            pretty("updateTask", Some(args))
        }
        TaskCommand::Delete { id: arg } => delete("task", arg)?,
        TaskCommand::Status { id: arg, to } => {
            let args = json!({ "kind": "task", "id": id(arg)?, "status": flags::required(to, "to")? });
            call("setStatus", Some(args), format::detail)
        }
    })
}

fn plan_logtime(command: &LogtimeCommand, input: &mut Input, today: String) -> Res<Call> {
    Ok(match command {
        LogtimeCommand::Add { id: arg, kind, hours, minutes, category, date, overtime, body: body_arg } => {
            let args = json!({
                "kind": flags::kind(kind, "task")?,
                "id": id(arg)?,
                "hours": flags::non_negative(hours, "hours")?.unwrap_or(0),
                "minutes": flags::non_negative(minutes, "minutes")?.unwrap_or(0),
                "category": flags::required(category, "category")?,
                "date": optional(date).unwrap_or(&today),
                "description": body(body_arg, true, input)?.unwrap_or_default(),
                "overtime": overtime,
            });
            call("logTime", Some(args), |r| format::timesheet_save("Logged", r))
        }
        LogtimeCommand::List { date, from, to, owner } => {
            let date = optional(date);
            let to = optional(to).or(date).unwrap_or(&today);
            let mut args = Map::new();
            args.insert("from".into(), optional(from).or(date).unwrap_or(to).into());
            args.insert("to".into(), to.into());
            insert_some(&mut args, "ownerId", optional(owner));
            call("timesheets", Some(Value::Object(args)), format::timesheets)
        }
        LogtimeCommand::Update { id: arg, hours, minutes, category, date, overtime, no_overtime, body: body_arg } => {
            let mut args = Map::new();
            args.insert("id".into(), id(arg)?.into());
            insert_some(&mut args, "hours", flags::non_negative(hours, "hours")?);
            insert_some(&mut args, "minutes", flags::non_negative(minutes, "minutes")?);
            insert_some(&mut args, "category", optional(category));
            insert_some(&mut args, "date", optional(date));
            insert_some(&mut args, "description", body(body_arg, false, input)?);
            if *overtime && *no_overtime {
                return Err(CliError::invalid("Use either --overtime or --no-overtime"));
            }
            insert_some(&mut args, "overtime", (*overtime || *no_overtime).then_some(*overtime));
            call("updateTimesheet", Some(Value::Object(args)), |r| format::timesheet_save("Updated", r))
        }
        LogtimeCommand::Delete { id: arg } => {
            call("deleteTimesheet", Some(Value::from(id(arg)?)), |r| format::timesheet_save("Deleted", r))
        }
        LogtimeCommand::Categories => pretty("logTimeCategories", None),
        LogtimeCommand::Hours { date } => {
            let date = optional(date).unwrap_or(&today).to_string();
            call("loggedHours", Some(Value::from(date.clone())), move |hours| {
                format!("{date}: {}h", format::js(Some(hours)))
            })
        }
    })
}

/// Prints like `printResult` / `reportCliError`: JSON envelopes on stdout, text errors on stderr.
pub struct Output<'a> {
    pub json: bool,
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
}

impl Output<'_> {
    pub fn success(&mut self, result: &Value, format: &Formatter) {
        let text = if self.json {
            format::pretty_json(&json!({ "id": "local", "ok": true, "result": result, "_meta": { "runtimeId": null } }))
        } else {
            format(result)
        };
        let _ = writeln!(self.out, "{text}");
    }

    pub fn failure(&mut self, error: &CliError) {
        if self.json {
            let envelope = json!({
                "id": "local",
                "ok": false,
                "error": { "code": error.code, "message": error.message },
                "_meta": { "runtimeId": null },
            });
            let _ = writeln!(self.out, "{}", format::pretty_json(&envelope));
        } else {
            let _ = writeln!(self.err, "{}", error.message);
        }
    }
}

/// Runs one `zerux pms` command; returns the exit code.
pub async fn execute(
    args: &PmsArgs,
    input: &mut Input<'_>,
    service: impl FnOnce() -> std::io::Result<zerux_pms::Service>,
    output: &mut Output<'_>,
) -> u8 {
    let answered = match plan(&args.command, input) {
        Ok(call) => match service() {
            Ok(service) => service.run_agent_action(call.action, call.args).await.map(|result| (result, call.format, call.needs_connected)).map_err(CliError::runtime),
            Err(error) => Err(CliError::runtime(format!("Could not read Zerux's data: {error}"))),
        },
        Err(error) => Err(error),
    };
    match answered {
        Ok((result, format, needs_connected)) => {
            output.success(&result, &format);
            let connected = result.get("state").and_then(Value::as_str) == Some("connected");
            u8::from(needs_connected && !connected)
        }
        Err(error) => {
            output.failure(&error);
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use clap::Parser;
    use zerux_pms::{SecretStore, ServiceOptions};

    use super::*;

    fn parse(line: &[&str]) -> PmsArgs {
        let argv = line.iter().copied();
        PmsArgs::try_parse_from(argv).unwrap_or_else(|e| panic!("{line:?}: {e}"))
    }

    fn plan_of(line: &[&str]) -> Res<(&'static str, Option<Value>)> {
        let args = parse(line);
        let mut stdin = || Ok(b"from stdin\n".to_vec());
        let mut input = Input { cwd: Path::new("/"), today: "2026-12-20", stdin: &mut stdin };
        plan(&args.command, &mut input).map(|call| (call.action, call.args))
    }

    fn args_of(line: &[&str]) -> (&'static str, String) {
        let (action, args) = plan_of(line).unwrap();
        (action, args.map(|a| a.to_string()).unwrap_or_default())
    }

    fn error_of(line: &[&str]) -> String {
        plan_of(line).err().expect("an error").message
    }

    #[test]
    fn builds_read_calls() {
        assert_eq!(args_of(&["pms", "whoami"]), ("getStatus", String::new()));
        assert_eq!(args_of(&["pms", "status"]), ("getStatus", String::new()));
        assert_eq!(args_of(&["pms", "status", "options", "--kind", "task"]), ("statusOptions", r#""task""#.into()));
        assert_eq!(args_of(&["pms", "show", "#1596498"]), ("getItem", r#"{"kind":"ticket","id":"1596498"}"#.into()));
        assert_eq!(
            args_of(&["pms", "show", "--id", "28073", "--kind", "task", "--json"]),
            ("getItem", r#"{"kind":"task","id":"28073"}"#.into())
        );
        assert_eq!(
            args_of(&["pms", "list", "--kind", "task", "--owner", "all", "--project", "12", "--offset", "20"]),
            ("list", r#"{"kind":"task","status":null,"search":"","offset":20,"ownerId":"all","projectId":"12"}"#.into())
        );
        assert_eq!(
            args_of(&["pms", "queue", "--role", "processing", "--user", "7", "--page", "2"]),
            (
                "queue",
                r#"{"filters":{"roles":["processing"],"user":"7","companies":[],"projectTypes":[],"projects":[],"departments":[]},"layout":"list","keyword":"","status":"","page":2,"quadrantPages":{},"pageSize":20}"#.into()
            )
        );
        assert_eq!(args_of(&["pms", "comment", "list", "5"]), ("comments", r#""5""#.into()));
        assert_eq!(args_of(&["pms", "images", "5"]), ("downloadImages", r#"{"id":"5"}"#.into()));
        assert_eq!(
            args_of(&["pms", "fields", "--kind", "logtime"]),
            ("fields", r#"{"kind":"logtime","field":null}"#.into())
        );
        assert_eq!(
            args_of(&["pms", "project", "list", "--search", "Đà Thử"]),
            ("projects", r#"{"search":"Đà Thử","status":null,"offset":0}"#.into())
        );
        assert_eq!(
            args_of(&["pms", "logtime", "list", "--date", "2026-12-01"]),
            ("timesheets", r#"{"from":"2026-12-01","to":"2026-12-01"}"#.into())
        );
        assert_eq!(
            args_of(&["pms", "logtime", "list", "--from", "2026-12-14", "--owner", "3"]),
            ("timesheets", r#"{"from":"2026-12-14","to":"2026-12-20","ownerId":"3"}"#.into())
        );
        assert_eq!(args_of(&["pms", "logtime", "hours"]), ("loggedHours", r#""2026-12-20""#.into()));
        assert_eq!(
            args_of(&["pms", "report", "preview", "--type", "week"]),
            ("reportPreview", r#"{"type":"week","date":"2026-12-20"}"#.into())
        );
    }

    #[test]
    fn builds_write_calls() {
        assert_eq!(
            args_of(&["pms", "comment", "add", "5", "--body-file", "-", "--reply-to", "9"]),
            ("addComment", r#"{"id":"5","text":"from stdin\n","parentId":"9"}"#.into())
        );
        assert_eq!(
            args_of(&[
                "pms", "ticket", "create", "--title", "Lỗi ZNS", "--project", "#77", "--status", "Open", "--body", "-x",
                "--fields-json", r#"{"ticketstatus":"Wait","processing_user_id":5}"#,
            ]),
            (
                "createTicket",
                r#"{"fields":{"ticketstatus":"Open","processing_user_id":"5","ticket_title":"Lỗi ZNS","description":"-x","related_project":"77"}}"#.into()
            )
        );
        assert_eq!(
            args_of(&["pms", "task", "create", "--project", "77", "--name", "Fix", "--type", "Dev", "--assignee", "4"]),
            (
                "createTask",
                r#"{"projectId":"77","fields":{"projecttaskname":"Fix","projecttasktype":"Dev","assigned_user_id":"Users:4"}}"#.into()
            )
        );
        assert_eq!(
            args_of(&["pms", "task", "status", "28073", "--to", "Completed"]),
            ("setStatus", r#"{"kind":"task","id":"28073","status":"Completed"}"#.into())
        );
        assert_eq!(args_of(&["pms", "task", "delete", "3"]), ("deleteRecord", r#"{"kind":"task","id":"3"}"#.into()));
        assert_eq!(
            args_of(&["pms", "ticket", "take", "5", "--no-task"]),
            ("takeTicket", r#"{"ticketId":"5","fields":{},"taskType":null,"createTask":false}"#.into())
        );
        assert_eq!(
            args_of(&["pms", "ticket", "finish", "5", "--status", "Closed", "--cause", "c", "--solution", "s", "--commit", "abc"]),
            (
                "finishTicket",
                r#"{"ticketId":"5","status":"Closed","cause":"c","solution":"s","gitCommit":"abc","fields":{}}"#.into()
            )
        );
        assert_eq!(
            args_of(&["pms", "ticket", "add-task", "5"]),
            ("createTicketTask", r#"{"ticketId":"5","title":"","taskType":null}"#.into())
        );
        assert_eq!(
            args_of(&["pms", "logtime", "add", "28073", "--hours", "1", "--category", "coding", "--body", "Fix"]),
            (
                "logTime",
                r#"{"kind":"task","id":"28073","hours":1,"minutes":0,"category":"coding","date":"2026-12-20","description":"Fix","overtime":false}"#.into()
            )
        );
        assert_eq!(
            args_of(&["pms", "logtime", "update", "7", "--minutes", "30", "--no-overtime"]),
            ("updateTimesheet", r#"{"id":"7","minutes":30,"overtime":false}"#.into())
        );
        assert_eq!(args_of(&["pms", "logtime", "delete", "7"]), ("deleteTimesheet", r#""7""#.into()));
        assert_eq!(
            args_of(&["pms", "report", "submit", "--type", "day", "--name", "Báo cáo", "--body", "b", "--to", "3", "--to", "4", "--draft"]),
            (
                "submitReport",
                r#"{"type":"day","date":"2026-12-20","name":"Báo cáo","description":"b","recipientIds":["3","4"],"draft":true}"#.into()
            )
        );
    }

    #[test]
    fn refuses_bad_flags_with_the_source_messages() {
        assert_eq!(error_of(&["pms", "show"]), "Missing required --id");
        assert_eq!(error_of(&["pms", "show", "abc"]), "--id takes a numeric PMS id, got \"abc\"");
        assert_eq!(error_of(&["pms", "list", "--kind", "bug"]), "--kind must be ticket or task");
        assert_eq!(error_of(&["pms", "task", "create", "--name", "x"]), "Missing --project (see zerux pms project list)");
        assert_eq!(error_of(&["pms", "comment", "add", "5"]), "Missing --body or --body-file");
        assert_eq!(error_of(&["pms", "logtime", "add", "5", "--body", "b"]), "Missing required --category");
        assert_eq!(error_of(&["pms", "logtime", "update", "5", "--overtime", "--no-overtime"]), "Use either --overtime or --no-overtime");
        assert_eq!(error_of(&["pms", "queue", "--page", "0"]), "Invalid positive integer for --page");
        assert_eq!(error_of(&["pms", "ticket", "finish", "5", "--status", "Closed", "--cause", "c"]), "Missing --solution or --solution-file");
        assert_eq!(error_of(&["pms", "report", "submit", "--type", "day", "--body", "b"]), "Missing required --name");
        assert!(PmsArgs::try_parse_from(["pms", "show", "1", "--id", "2"]).is_err());
    }

    struct MemoryStore(Mutex<Option<String>>);

    impl SecretStore for MemoryStore {
        fn get(&self) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn set(&self, value: &str) -> Result<(), String> {
            *self.0.lock().unwrap() = Some(value.into());
            Ok(())
        }
        fn delete(&self) -> Result<(), String> {
            *self.0.lock().unwrap() = None;
            Ok(())
        }
    }

    struct DeniedStore;

    impl SecretStore for DeniedStore {
        fn get(&self) -> Result<Option<String>, String> {
            Err("User interaction is not allowed.".into())
        }
        fn set(&self, _: &str) -> Result<(), String> {
            Err("denied".into())
        }
        fn delete(&self) -> Result<(), String> {
            Err("denied".into())
        }
    }

    fn offline_service(store: Arc<dyn SecretStore>) -> zerux_pms::Service {
        let mut options = ServiceOptions::new("/nonexistent/zerux-cli-test".into(), store);
        options.skill_config = "/nonexistent/zerux-cli-test/config.json".into();
        zerux_pms::Service::new(options)
    }

    async fn run(line: &[&str], store: Arc<dyn SecretStore>) -> (u8, String, String) {
        let args = parse(line);
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut stdin = || Ok(Vec::new());
        let mut input = Input { cwd: Path::new("/"), today: "2026-12-20", stdin: &mut stdin };
        let mut output = Output { json: args.json, out: &mut out, err: &mut err };
        let code = execute(&args, &mut input, || Ok(offline_service(store)), &mut output).await;
        (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
    }

    #[tokio::test]
    async fn reports_no_account_without_the_network() {
        let empty = || Arc::new(MemoryStore(Mutex::new(None))) as Arc<dyn SecretStore>;
        assert_eq!(
            run(&["pms", "status"], empty()).await,
            (1, "PMS is not connected. Connect it in Settings → Integrations.\n".into(), String::new())
        );
        assert_eq!(
            run(&["pms", "whoami"], empty()).await,
            (0, "{\n  \"state\": \"not-configured\",\n  \"skillConfigFound\": false\n}\n".into(), String::new())
        );
        assert_eq!(
            run(&["pms", "users"], empty()).await,
            (1, String::new(), "PMS is not connected. Connect it in Settings → Integrations.\n".into())
        );
        assert_eq!(
            run(&["pms", "list", "--json"], empty()).await,
            (
                1,
                "{\n  \"id\": \"local\",\n  \"ok\": false,\n  \"error\": {\n    \"code\": \"runtime_error\",\n    \"message\": \"PMS is not connected. Connect it in Settings → Integrations.\"\n  },\n  \"_meta\": {\n    \"runtimeId\": null\n  }\n}\n".into(),
                String::new()
            )
        );
        assert_eq!(
            run(&["pms", "status", "--json"], empty()).await.1,
            "{\n  \"id\": \"local\",\n  \"ok\": true,\n  \"result\": {\n    \"state\": \"not-configured\",\n    \"skillConfigFound\": false\n  },\n  \"_meta\": {\n    \"runtimeId\": null\n  }\n}\n"
        );
        assert_eq!(
            run(&["pms", "show", "x"], empty()).await,
            (1, String::new(), "--id takes a numeric PMS id, got \"x\"\n".into())
        );
    }

    #[tokio::test]
    async fn explains_a_denied_keychain() {
        let (code, _, err) = run(&["pms", "users"], Arc::new(DeniedStore)).await;
        assert_eq!(code, 1);
        assert_eq!(
            err,
"Could not read the saved PMS account. Allow Zerux to use the keychain, or connect again.\n"
        );
    }
}
