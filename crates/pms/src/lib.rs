//! CloudGO PMS: tickets, tasks, the dashboard with its SLA and KPI reports, timesheets, work
//! reports, comments and attachments.

mod account;
mod args;
mod client;
mod collate;
mod core;
mod dashboard;
mod dashboard_scope;
mod dates;
mod edits;
mod js;
mod kpi;
mod records;
mod report_ai;
mod reports;
mod sla;
mod ticket_rules;
mod timesheets;
mod workflow;

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;

pub use account::{AccountSources, SecretStore};
pub use report_ai::{Generation, GenerationFuture, ReportGenerator, cli_generator, default_generator};

/// Actions shared by the IPC channels and the `zerux.pms` RPC method (`PMS_AGENT_ACTIONS`).
pub const AGENT_ACTIONS: [&str; 30] = [
    "getStatus",
    "list",
    "queue",
    "getItem",
    "statusOptions",
    "logTimeCategories",
    "setStatus",
    "saveTicket",
    "takeTicket",
    "finishTicket",
    "ticketTasks",
    "createTicketTask",
    "users",
    "ticketFieldOptions",
    "logTime",
    "loggedHours",
    "timesheets",
    "updateTimesheet",
    "deleteTimesheet",
    "createTicket",
    "createTask",
    "updateTask",
    "deleteRecord",
    "projects",
    "fields",
    "reportPreview",
    "submitReport",
    "comments",
    "addComment",
    "downloadImages",
];

/// App-only channels (account changes, dashboard, AI writer).
pub const UI_CHANNELS: [&str; 13] = [
    "ticketReferences",
    "connect",
    "connectFromSkillConfig",
    "disconnect",
    "dashboardOverview",
    "dashboardReport",
    "dashboardDrill",
    "dashboardSla",
    "dashboardSlaDrill",
    "dashboardKpi",
    "dashboardKpiDrill",
    "writeReport",
    "cancelWriteReport",
];

/// Where the service keeps and finds things.
pub struct ServiceOptions {
    pub data_dir: PathBuf,
    pub secret_store: Arc<dyn SecretStore>,
    /// The `/pms` agent skill config (`~/.omp/skills/pms/config.json`).
    pub skill_config: PathBuf,
    pub report_generator: ReportGenerator,
}

impl ServiceOptions {
    pub fn new(data_dir: PathBuf, secret_store: Arc<dyn SecretStore>) -> Self {
        Self {
            data_dir,
            secret_store,
            skill_config: account::default_skill_config_path(),
            report_generator: default_generator(),
        }
    }
}

pub struct Service {
    pms: core::Pms,
}

impl Service {
    pub fn new(options: ServiceOptions) -> Self {
        let sources = AccountSources {
            store: options.secret_store,
            skill_config: options.skill_config,
        };
        let writer = report_ai::WriterState::new(options.report_generator);
        Self { pms: core::Pms::new(sources, options.data_dir, writer) }
    }

    /// Replaces the agent `writeReport` runs (e.g. with the user's Source Control AI agent).
    pub fn set_report_generator(&self, generator: ReportGenerator) {
        self.pms.report_writer.set_generator(generator);
    }

    /// `action` with its arguments.
    pub async fn invoke(&self, action: &str, args: Vec<Value>) -> Result<Value, String> {
        let no_handler = || format!("Unknown PMS action: {action}");
        let input = args.first();
        match action {
            "connect" => self.pms.connect(input).await,
            "connectFromSkillConfig" => self.pms.connect_from_skill_config().await,
            "disconnect" => self.pms.disconnect().await,
            "dashboardOverview" => self.pms.dashboard_overview(input).await,
            "dashboardReport" => self.pms.dashboard_report(input).await,
            "dashboardDrill" => self.pms.dashboard_drill(input).await,
            "dashboardSla" => self.pms.dashboard_sla(input).await,
            "dashboardSlaDrill" => self.pms.dashboard_sla_drill(input).await,
            "dashboardKpi" => self.pms.dashboard_kpi(input).await,
            "dashboardKpiDrill" => self.pms.dashboard_kpi_drill(input).await,
            "ticketReferences" => self.pms.ticket_references(input).await,
            "writeReport" => self.pms.write_report(input).await,
            "cancelWriteReport" => {
                self.pms.cancel_write_report();
                Ok(Value::Null)
            }
            action if AGENT_ACTIONS.contains(&action) => self.run_action(action, input).await,
            _ => Err(no_handler()),
        }
    }

    /// The `zerux.pms` RPC method: one of [`AGENT_ACTIONS`] with its argument.
    pub async fn run_agent_action(&self, action: &str, args: Option<Value>) -> Result<Value, String> {
        if !AGENT_ACTIONS.contains(&action) {
            return Err(format!("Unknown PMS action: {action}"));
        }
        self.run_action(action, args.as_ref()).await
    }

    async fn run_action(&self, action: &str, input: Option<&Value>) -> Result<Value, String> {
        let pms = &self.pms;
        match action {
            "getStatus" => Ok(pms.status().await),
            "list" => pms.list(input).await,
            "queue" => pms.queue(input).await,
            "getItem" => pms.get_item_input(input).await,
            "statusOptions" => pms.status_options(input).await,
            "logTimeCategories" => pms.log_time_categories().await,
            "setStatus" => pms.set_status(input).await,
            "saveTicket" => pms.save_ticket(input).await,
            "takeTicket" => pms.take_ticket(input).await,
            "finishTicket" => pms.finish_ticket(input).await,
            "ticketTasks" => pms.ticket_tasks(input).await,
            "createTicketTask" => pms.create_ticket_task(input).await,
            "users" => pms.users().await.map(Value::Array),
            "ticketFieldOptions" => pms.ticket_field_options(input).await,
            "logTime" => pms.log_time(input).await,
            "loggedHours" => pms.logged_hours(input).await,
            "timesheets" => pms.timesheets(input).await,
            "updateTimesheet" => pms.update_timesheet(input).await,
            "deleteTimesheet" => pms.delete_timesheet(input).await,
            "createTicket" => pms.create_ticket(input).await,
            "createTask" => pms.create_task(input).await,
            "updateTask" => pms.update_task(input).await,
            "deleteRecord" => pms.delete_record(input).await,
            "projects" => pms.projects(input).await,
            "fields" => pms.fields(input).await,
            "reportPreview" => pms.report_preview(input).await,
            "submitReport" => pms.submit_report(input).await,
            "comments" => pms.comments(input).await,
            "addComment" => pms.add_comment(input).await,
            "downloadImages" => pms.download_images(input).await,
            _ => Err(format!("Unknown PMS action: {action}")),
        }
    }
}

