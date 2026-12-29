//! The flags of `zerux pms`.

use clap::{Args, Parser, Subcommand};

const PMS_NOTE: &str = "Notes:\n  `zerux pms guide` prints how an agent works with these commands, and when it may write.\n  Runs without the Zerux app, with the PMS account connected in Zerux Settings → Integrations.\n  The account is read from the macOS keychain; the first time, macOS asks to let `zerux` read it: choose Always Allow.";

#[derive(Parser, Debug)]
#[command(
    name = "zerux pms",
    about = "CloudGO PMS: tickets, tasks, comments, time logs and reports",
    override_usage = "zerux pms <command> [options]",
    subcommand_required = true,
    arg_required_else_help = true,
    after_help = PMS_NOTE
)]
pub struct PmsArgs {
    /// Emit machine-readable JSON
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: PmsCommand,
}

/// `<id>` or `--id <id>`.
#[derive(Args, Debug, Default, Clone)]
pub struct IdArg {
    /// PMS record id (a leading # is ignored)
    #[arg(value_name = "ID")]
    pub id: Option<String>,
    /// Same as the positional id
    #[arg(long = "id", value_name = "ID", conflicts_with = "id")]
    pub id_flag: Option<String>,
}

impl IdArg {
    pub fn value(&self) -> Option<&str> {
        self.id.as_deref().or(self.id_flag.as_deref())
    }
}

#[derive(Args, Debug, Default, Clone)]
pub struct BodyArg {
    /// Text
    #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
    pub body: Option<String>,
    /// Read the text from a file, or stdin with -
    #[arg(long = "body-file", value_name = "PATH|-")]
    pub body_file: Option<String>,
}

#[derive(Args, Debug, Default, Clone)]
pub struct FieldsArg {
    /// More PMS fields as a JSON object, e.g. '{"ticketstatus":"Open"}'
    #[arg(long = "fields-json", value_name = "JSON", allow_hyphen_values = true)]
    pub fields_json: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum PmsCommand {
    #[command(
        about = "Show the connected PMS account",
        override_usage = "zerux pms whoami [--json]",
        after_help = "Notes:\n  Runs without the Zerux app, with the PMS account connected in Zerux Settings → Integrations."
    )]
    Whoami,
    #[command(
        about = "Show whether a PMS account is connected",
        override_usage = "zerux pms status [--json]\n       zerux pms status options [--kind ticket|task] [--json]",
        after_help = "Notes:\n  Exits 1 when no account is connected or it cannot be read."
    )]
    Status(StatusArgs),
    #[command(
        about = "Read a PMS ticket or task: fields, sections, images, next statuses",
        override_usage = "zerux pms show <id> [--kind ticket|task] [--json]",
        after_help = "Examples:\n  $ zerux pms show 1596498\n  $ zerux pms show 28073 --kind task --json"
    )]
    Show {
        #[command(flatten)]
        id: IdArg,
        /// ticket (default) or task
        #[arg(long, value_name = "ticket|task")]
        kind: Option<String>,
    },
    #[command(
        about = "List PMS tickets or tasks",
        override_usage = "zerux pms list [--kind ticket|task] [--status <s>] [--search <text>] [--owner <userId|all>] [--project <projectId>] [--offset <n>] [--json]"
    )]
    List {
        /// ticket (default) or task
        #[arg(long, value_name = "ticket|task")]
        kind: Option<String>,
        /// Only this status
        #[arg(long, value_name = "S")]
        status: Option<String>,
        /// Text to search for
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        search: Option<String>,
        /// Owner user id, or all (default: you)
        #[arg(long, value_name = "userId|all")]
        owner: Option<String>,
        /// Only items of this project
        #[arg(long, value_name = "projectId")]
        project: Option<String>,
        /// Skip this many items
        #[arg(long, value_name = "N")]
        offset: Option<String>,
    },
    #[command(
        about = "List open tickets as the PMS Ticket Dashboard ranks them",
        override_usage = "zerux pms queue [--role all|processing|verification|analysis|reception] [--status <s>] [--search <text>] [--user <userId>] [--page <n>] [--json]"
    )]
    Queue {
        /// Your role on the ticket (default: all)
        #[arg(long, value_name = "ROLE")]
        role: Option<String>,
        /// Only this status
        #[arg(long, value_name = "S")]
        status: Option<String>,
        /// Text to search for
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        search: Option<String>,
        /// Whose queue (default: you)
        #[arg(long, value_name = "userId")]
        user: Option<String>,
        /// Page number, from 1
        #[arg(long, value_name = "N")]
        page: Option<String>,
    },
    /// Comments on a ticket or task
    #[command(subcommand_required = true, arg_required_else_help = true)]
    Comment {
        #[command(subcommand)]
        command: CommentCommand,
    },
    #[command(
        about = "Download a ticket's attached images to a local temp folder",
        override_usage = "zerux pms images <ticketId> [--name <text>] [--json]",
        after_help = "Notes:\n  Prints each local file path; open the files to view the images.\n  --name keeps only images whose name contains the text."
    )]
    Images {
        #[command(flatten)]
        id: IdArg,
        /// Keep only images whose name contains this text
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        name: Option<String>,
    },
    #[command(
        about = "List PMS users (ids for --owner, --user and report --to)",
        override_usage = "zerux pms users [--json]"
    )]
    Users,
    /// Tickets: create, take, update, finish, link tasks
    #[command(subcommand_required = true, arg_required_else_help = true)]
    Ticket {
        #[command(subcommand)]
        command: TicketCommand,
    },
    /// Tasks: create, update, set status, delete
    #[command(subcommand_required = true, arg_required_else_help = true)]
    Task {
        #[command(subcommand)]
        command: TaskCommand,
    },
    /// Projects
    #[command(subcommand_required = true, arg_required_else_help = true)]
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },
    #[command(
        about = "List fields of tickets, tasks, timesheets or projects, with picklist values",
        override_usage = "zerux pms fields [--kind ticket|task|logtime|project] [--field <name>] [--json]",
        after_help = "Examples:\n  $ zerux pms fields --kind task --field projecttasktype"
    )]
    Fields {
        /// ticket (default), task, logtime or project
        #[arg(long, value_name = "KIND")]
        kind: Option<String>,
        /// Only this field
        #[arg(long, value_name = "NAME")]
        field: Option<String>,
    },
    /// Time logs (timesheets)
    #[command(subcommand_required = true, arg_required_else_help = true)]
    Logtime {
        #[command(subcommand)]
        command: LogtimeCommand,
    },
    /// Daily and weekly reports
    #[command(subcommand_required = true, arg_required_else_help = true)]
    Report {
        #[command(subcommand)]
        command: ReportCommand,
    },
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct StatusArgs {
    #[command(subcommand)]
    pub command: Option<StatusCommand>,
}

#[derive(Subcommand, Debug)]
pub enum StatusCommand {
    #[command(
        about = "List the status picklist of tickets or tasks",
        override_usage = "zerux pms status options [--kind ticket|task] [--json]"
    )]
    Options {
        /// ticket (default) or task
        #[arg(long, value_name = "ticket|task")]
        kind: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum CommentCommand {
    #[command(
        about = "List comments and replies on a ticket or task",
        override_usage = "zerux pms comment list <id> [--json]"
    )]
    List {
        #[command(flatten)]
        id: IdArg,
    },
    #[command(
        about = "Comment on a ticket or task as the connected user",
        override_usage = "zerux pms comment add <id> (--body <text> | --body-file <path|->) [--reply-to <commentId>] [--json]"
    )]
    Add {
        #[command(flatten)]
        id: IdArg,
        #[command(flatten)]
        body: BodyArg,
        /// Reply to this comment
        #[arg(long = "reply-to", value_name = "commentId")]
        reply_to: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum TicketCommand {
    #[command(
        about = "Create a ticket",
        override_usage = "zerux pms ticket create --title <text> [--project <projectId>] [--category <c>] [--priority <p>] [--status <s>] [--body <text> | --body-file <path|->] [--fields-json <json>] [--json]",
        after_help = "Notes:\n  Người xử lý / xác minh / tiếp nhận go in --fields-json as processing_user_id, verification_user_id, reception_user_id (user ids)."
    )]
    Create {
        /// Ticket title
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        title: Option<String>,
        /// Project id
        #[arg(long, value_name = "projectId")]
        project: Option<String>,
        /// Ticket category
        #[arg(long, value_name = "C")]
        category: Option<String>,
        /// Ticket priority
        #[arg(long, value_name = "P")]
        priority: Option<String>,
        /// Ticket status
        #[arg(long, value_name = "S")]
        status: Option<String>,
        #[command(flatten)]
        body: BodyArg,
        #[command(flatten)]
        fields: FieldsArg,
    },
    #[command(about = "Delete a ticket", override_usage = "zerux pms ticket delete <ticketId> [--json]")]
    Delete {
        #[command(flatten)]
        id: IdArg,
    },
    #[command(
        about = "List picklist values of a ticket field",
        override_usage = "zerux pms ticket options --field <name> [--json]"
    )]
    Options {
        /// Ticket field name
        #[arg(long, value_name = "NAME")]
        field: Option<String>,
    },
    #[command(
        about = "List tasks linked to a ticket with logged hours",
        override_usage = "zerux pms ticket tasks <ticketId> [--json]"
    )]
    Tasks {
        #[command(flatten)]
        id: IdArg,
    },
    #[command(
        about = "Take a ticket: move it to In Progress and create the linked task",
        override_usage = "zerux pms ticket take <ticketId> [--task-type <type>] [--no-task] [--fields-json <json>] [--json]",
        after_help = "Notes:\n  When PMS needs more fields or a task type, the result lists them; rerun with them."
    )]
    Take {
        #[command(flatten)]
        id: IdArg,
        /// Type of the task to create
        #[arg(long = "task-type", value_name = "TYPE")]
        task_type: Option<String>,
        /// Do not create the linked task
        #[arg(long = "no-task")]
        no_task: bool,
        #[command(flatten)]
        fields: FieldsArg,
    },
    #[command(
        about = "Change a ticket status and/or fields",
        override_usage = "zerux pms ticket update <ticketId> [--status <s>] [--fields-json <json>] [--json]"
    )]
    Update {
        #[command(flatten)]
        id: IdArg,
        /// New status
        #[arg(long, value_name = "S")]
        status: Option<String>,
        #[command(flatten)]
        fields: FieldsArg,
    },
    #[command(
        about = "Finish a ticket: write cause and solution, set status, close linked tasks",
        override_usage = "zerux pms ticket finish <ticketId> --status <s> (--cause <text> | --cause-file <path|->) (--solution <text> | --solution-file <path|->) [--commit <text>] [--fields-json <json>] [--json]"
    )]
    Finish {
        #[command(flatten)]
        id: IdArg,
        /// Final status
        #[arg(long, value_name = "S")]
        status: Option<String>,
        /// Cause of the problem
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        cause: Option<String>,
        /// Read the cause from a file, or stdin with -
        #[arg(long = "cause-file", value_name = "PATH|-")]
        cause_file: Option<String>,
        /// The solution
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        solution: Option<String>,
        /// Read the solution from a file, or stdin with -
        #[arg(long = "solution-file", value_name = "PATH|-")]
        solution_file: Option<String>,
        /// Git commit of the fix
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        commit: Option<String>,
        #[command(flatten)]
        fields: FieldsArg,
    },
    #[command(
        about = "Create another task linked to a ticket",
        override_usage = "zerux pms ticket add-task <ticketId> [--title <text>] [--task-type <type>] [--json]"
    )]
    AddTask {
        #[command(flatten)]
        id: IdArg,
        /// Task title (default: the ticket title)
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        title: Option<String>,
        /// Task type
        #[arg(long = "task-type", value_name = "TYPE")]
        task_type: Option<String>,
    },
}

macro_rules! task_usage {
    () => {
        "[--name <text>] [--type <projecttasktype>] [--status <s>] [--priority low|normal|high|very_high] [--progress <0-100>] [--start-date YYYY-MM-DD] [--end-date YYYY-MM-DD] [--start-date-plan YYYY-MM-DD] [--end-date-plan YYYY-MM-DD] [--assignee <userId>] [--body <text> | --body-file <path|->] [--fields-json <json>]"
    };
}

macro_rules! task_date_note {
    () => {
        "Plan dates copy the actual ones unless given; the status sets dates and progress it implies (In Progress starts today, Completed ends today at 100%)."
    };
}

#[derive(Args, Debug, Default, Clone)]
pub struct TaskFieldArgs {
    /// Task name
    #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
    pub name: Option<String>,
    /// Task type (projecttasktype)
    #[arg(long = "type", value_name = "TYPE")]
    pub task_type: Option<String>,
    /// Task status
    #[arg(long, value_name = "S")]
    pub status: Option<String>,
    /// low, normal, high or very_high
    #[arg(long, value_name = "P")]
    pub priority: Option<String>,
    /// Progress, 0-100
    #[arg(long, value_name = "0-100")]
    pub progress: Option<String>,
    /// Actual start date
    #[arg(long = "start-date", value_name = "YYYY-MM-DD")]
    pub start_date: Option<String>,
    /// Actual end date
    #[arg(long = "end-date", value_name = "YYYY-MM-DD")]
    pub end_date: Option<String>,
    /// Planned start date
    #[arg(long = "start-date-plan", value_name = "YYYY-MM-DD")]
    pub start_date_plan: Option<String>,
    /// Planned end date
    #[arg(long = "end-date-plan", value_name = "YYYY-MM-DD")]
    pub end_date_plan: Option<String>,
    /// Assignee user id
    #[arg(long, value_name = "userId")]
    pub assignee: Option<String>,
    #[command(flatten)]
    pub body: BodyArg,
    #[command(flatten)]
    pub fields: FieldsArg,
}

#[derive(Subcommand, Debug)]
pub enum TaskCommand {
    #[command(
        about = "Create a task under a project (mine, Open, normal priority unless set)",
        override_usage = concat!("zerux pms task create --project <projectId> --name <text> --type <projecttasktype> ", task_usage!(), " [--json]"),
        after_help = concat!("Notes:\n  ", task_date_note!(), "\n  Without --type the result lists the task types to choose from.")
    )]
    Create {
        /// Project id (see zerux pms project list)
        #[arg(long, value_name = "projectId")]
        project: Option<String>,
        #[command(flatten)]
        task: TaskFieldArgs,
    },
    #[command(
        about = "Change task fields",
        override_usage = concat!("zerux pms task update <taskId> ", task_usage!(), " [--json]"),
        after_help = concat!("Notes:\n  ", task_date_note!())
    )]
    Update {
        #[command(flatten)]
        id: IdArg,
        #[command(flatten)]
        task: TaskFieldArgs,
    },
    #[command(about = "Delete a task", override_usage = "zerux pms task delete <taskId> [--json]")]
    Delete {
        #[command(flatten)]
        id: IdArg,
    },
    #[command(
        about = "Set a task status (dates and progress follow PMS rules)",
        override_usage = "zerux pms task status <taskId> --to <status> [--json]"
    )]
    Status {
        #[command(flatten)]
        id: IdArg,
        /// New status
        #[arg(long, value_name = "STATUS")]
        to: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum ProjectCommand {
    #[command(
        about = "Find projects by name (ids for --project)",
        override_usage = "zerux pms project list [--search <name>] [--status <s>] [--offset <n>] [--json]",
        after_help = "Notes:\n  Accents matter: \"Đà Thử\" matches, \"Da Thu\" does not."
    )]
    List {
        /// Part of the project name
        #[arg(long, value_name = "NAME", allow_hyphen_values = true)]
        search: Option<String>,
        /// Only this status
        #[arg(long, value_name = "S")]
        status: Option<String>,
        /// Skip this many projects
        #[arg(long, value_name = "N")]
        offset: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum LogtimeCommand {
    #[command(
        about = "Log time on a ticket or task",
        override_usage = "zerux pms logtime add <id> --kind ticket|task [--hours <n>] [--minutes <n>] --category <value> [--date YYYY-MM-DD] [--overtime] (--body <text> | --body-file <path|->) [--json]",
        after_help = "Notes:\n  On a task, its actual and plan start/end dates are then set to the span of the task's timesheets.\n\nExamples:\n  $ zerux pms logtime add 28073 --kind task --hours 1 --category coding --body \"Fix\""
    )]
    Add {
        #[command(flatten)]
        id: IdArg,
        /// task (default) or ticket
        #[arg(long, value_name = "ticket|task")]
        kind: Option<String>,
        /// Hours
        #[arg(long, value_name = "N")]
        hours: Option<String>,
        /// Minutes
        #[arg(long, value_name = "N")]
        minutes: Option<String>,
        /// Time-log category (see zerux pms logtime categories)
        #[arg(long, value_name = "VALUE")]
        category: Option<String>,
        /// Day (default: today)
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
        /// Mark the time as overtime
        #[arg(long)]
        overtime: bool,
        #[command(flatten)]
        body: BodyArg,
    },
    #[command(
        about = "List timesheets between two days with ids, hours and the record logged on",
        override_usage = "zerux pms logtime list [--date YYYY-MM-DD | --from YYYY-MM-DD --to YYYY-MM-DD] [--owner <userId|all>] [--json]",
        after_help = "Notes:\n  Defaults to today; --owner defaults to you."
    )]
    List {
        /// One day
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
        /// First day
        #[arg(long, value_name = "YYYY-MM-DD")]
        from: Option<String>,
        /// Last day
        #[arg(long, value_name = "YYYY-MM-DD")]
        to: Option<String>,
        /// Owner user id, or all (default: you)
        #[arg(long, value_name = "userId|all")]
        owner: Option<String>,
    },
    #[command(
        about = "Change a timesheet",
        override_usage = "zerux pms logtime update <timesheetId> [--hours <n>] [--minutes <n>] [--category <value>] [--date YYYY-MM-DD] [--overtime | --no-overtime] [--body <text> | --body-file <path|->] [--json]",
        after_help = "Notes:\n  A task's dates then follow the span of its timesheets."
    )]
    Update {
        #[command(flatten)]
        id: IdArg,
        /// Hours
        #[arg(long, value_name = "N")]
        hours: Option<String>,
        /// Minutes
        #[arg(long, value_name = "N")]
        minutes: Option<String>,
        /// Time-log category
        #[arg(long, value_name = "VALUE")]
        category: Option<String>,
        /// Day
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
        /// Mark the time as overtime
        #[arg(long)]
        overtime: bool,
        /// Mark the time as not overtime
        #[arg(long = "no-overtime")]
        no_overtime: bool,
        #[command(flatten)]
        body: BodyArg,
    },
    #[command(
        about = "Delete a timesheet",
        override_usage = "zerux pms logtime delete <timesheetId> [--json]",
        after_help = "Notes:\n  A task's dates then follow the span of its remaining timesheets."
    )]
    Delete {
        #[command(flatten)]
        id: IdArg,
    },
    #[command(about = "List time-log categories", override_usage = "zerux pms logtime categories [--json]")]
    Categories,
    #[command(
        about = "Show hours logged on a day",
        override_usage = "zerux pms logtime hours [--date YYYY-MM-DD] [--json]"
    )]
    Hours {
        /// Day (default: today)
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum ReportCommand {
    #[command(
        about = "Preview the daily or weekly report from logged time",
        override_usage = "zerux pms report preview --type day|week [--date YYYY-MM-DD] [--json]"
    )]
    Preview {
        /// day or week
        #[arg(long = "type", value_name = "day|week")]
        report_type: Option<String>,
        /// A day of the report (default: today)
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
    },
    #[command(
        about = "Submit a daily or weekly report",
        override_usage = "zerux pms report submit --type day|week [--date YYYY-MM-DD] --name <title> (--body <text> | --body-file <path|->) [--to <userId>...] [--draft] [--json]",
        after_help = "Notes:\n  The report always goes to your PMS managers; --to adds more recipients."
    )]
    Submit {
        /// day or week
        #[arg(long = "type", value_name = "day|week")]
        report_type: Option<String>,
        /// A day of the report (default: today)
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
        /// Report title
        #[arg(long, value_name = "TITLE", allow_hyphen_values = true)]
        name: Option<String>,
        #[command(flatten)]
        body: BodyArg,
        /// Another recipient (repeatable)
        #[arg(long, value_name = "userId")]
        to: Vec<String>,
        /// Save as a draft
        #[arg(long)]
        draft: bool,
    },
}
