import type { PmsStatusOption } from "./pms-types";

/** Roles a ticket can hold an employee in, in PMS order; no role picked means every role. */
export const PMS_QUEUE_ROLES = ["processing", "verification", "analysis", "reception"] as const;
export type PmsQueueRole = (typeof PMS_QUEUE_ROLES)[number];
/** Rows per page PMS accepts for the list and project layouts and per Eisenhower quadrant. */
export const PMS_DASHBOARD_PAGE_SIZES = [5, 10, 20, 50, 100] as const;
export const PMS_DASHBOARD_DEFAULT_PAGE_SIZE = 20;
export type PmsQueueLayout = "eisenhower" | "list" | "project";
export type PmsQuadrant = "do_now" | "plan" | "delegate" | "limit";

/** One open ticket as the PMS Ticket Dashboard ranks it. */
export type PmsQueueRow = {
  id: string;
  number: string;
  title: string;
  status: string;
  priority: string;
  category: string;
  roles: string[];
  /** Fields the next step still needs, as the dashboard names them. */
  missing: string[];
  /** YYYY-MM-DD or empty. */
  due: string;
  late: boolean;
  lateDays: number;
  soon: boolean;
  stale: boolean;
  ageDays: number;
  project: string;
  /** Mức độ quan trọng = Quan trọng. */
  important: boolean;
  /** Người tiếp nhận / xử lý names, empty when unset. */
  receptionName: string;
  processingName: string;
  /** Minutes of the SLA standard time; 0 without an SLA category. */
  slaTotal: number;
  /** Minutes still left, negative once past; meaningful only when `slaTotal` > 0. */
  slaLeft: number;
  slaSoon: boolean;
  slaOver: boolean;
};

export type PmsQueueBucket = { key: string; total: number; late: number; rows: PmsQueueRow[] };

/** The Ticket Dashboard filters every section (overview, detail, report) runs under; an empty list means all. */
export type PmsDashboardFilters = {
  roles: PmsQueueRole[];
  /** An employee id, or empty for every employee; the user's own when absent. */
  user?: string;
  companies: string[];
  /** `helpdesk_project_type` values. */
  projectTypes: string[];
  /** Project names or `PMS_NO_PROJECT`. */
  projects: string[];
  /** Departments of the employees holding the tickets. */
  departments: string[];
};

/** Tickets without a project, as the dashboard keys them in filters and groups. */
export const PMS_NO_PROJECT = "__none__";

/** The filters PMS applied and the choices left under them. */
export type PmsDashboardScope = {
  /** PMS drops a filter value without tickets left; these are the ones it kept. */
  kept: Omit<PmsDashboardFilters, "roles" | "user">;
  companies: string[];
  projectTypes: PmsStatusOption[];
  projects: string[];
  departments: string[];
};

/** Open tickets behind one overview count: a KPI card, or one cell of the employee/project table. */
export type PmsDashboardOverviewDrill =
  | { type: "k"; value: PmsDashboardMetric }
  | {
      type: "g";
      kind: "user" | "project";
      value: string;
      metric: PmsDashboardMetric | "";
      /** An employee's project chip: that project only, or every project except the shown chips. */
      project?: string;
      exclude?: string[];
    };

export type PmsQueueArgs = {
  filters: PmsDashboardFilters;
  layout: PmsQueueLayout;
  keyword: string;
  status: string;
  /** 1-based page of the list/project layouts. */
  page: number;
  quadrantPages: Partial<Record<PmsQuadrant, number>>;
  /** One of `PMS_DASHBOARD_PAGE_SIZES`. */
  pageSize: number;
  /** Only the open tickets behind this overview count. */
  drill?: PmsDashboardOverviewDrill;
};

export type PmsQueue = {
  layout: PmsQueueLayout;
  scope: PmsDashboardScope;
  statuses: string[];
  total: number;
  /** Eisenhower quadrants or project groups; the list layout is one bucket keyed `all`. */
  buckets: PmsQueueBucket[];
  page: number;
  pageCount: number;
  /** Rows per quadrant page / list page, as PMS applied it. */
  pageSize: number;
};

/** Overview KPI columns in PMS order: open to-do, overdue, due soon, past SLA, near SLA, idle, missing fields, waiting for the customer, on hold. */
export const PMS_DASHBOARD_METRICS = [
  "all",
  "late",
  "soon",
  "sla_over",
  "sla_soon",
  "stale",
  "missing",
  "waitcus",
  "parked",
] as const;
export type PmsDashboardMetric = (typeof PMS_DASHBOARD_METRICS)[number];
export type PmsDashboardCounts = Record<PmsDashboardMetric, number>;

export type PmsDashboardOverview = {
  scope: PmsDashboardScope;
  kpis: PmsDashboardCounts;
  /** Per employee in the team view, with the projects they hold tickets in (busiest first). */
  byUser: {
    key: string;
    label: string;
    counts: PmsDashboardCounts;
    chips: { project: string; count: number }[];
  }[];
  byProject: { key: string; label: string; counts: PmsDashboardCounts }[];
};

/** Shown periods of a report, the picked one, the one it compares with and the same-span cutoff while it runs. */
export type PmsDashboardReportFrame = {
  period: PmsDashboardPeriod;
  buckets: string[];
  picked: string;
  previous: string;
  cutoff: string;
};

export type PmsDashboardPeriod = "week" | "month" | "quarter" | "year";
/** Report pane views in PMS order: intake & completion, SLA compliance, ticket KPI ranking. */
export const PMS_DASHBOARD_REPORT_VIEWS = ["volume", "sla", "kpi"] as const;
export type PmsDashboardReportView = (typeof PMS_DASHBOARD_REPORT_VIEWS)[number];
export const PMS_DASHBOARD_REPORT_GROUPS = ["project", "category", "type"] as const;
export type PmsDashboardReportGroup = (typeof PMS_DASHBOARD_REPORT_GROUPS)[number];
/** Ticket types PMS derives from the category, in its order (bug, support, change request, other). */
export const PMS_TICKET_TYPES = ["bug", "support", "request", "other"] as const;
export type PmsTicketType = (typeof PMS_TICKET_TYPES)[number];
/** Breakdowns of the bug tickets of the picked period: error origin and error cause. */
export const PMS_BUG_GROUPS = ["error_origin", "error_cause"] as const;
export type PmsBugGroup = (typeof PMS_BUG_GROUPS)[number];

export type PmsDashboardReportRow = {
  key: string;
  label: string;
  /** Tickets created in the period and where they stand now. */
  created: number;
  done: number;
  open: number;
  overdue: number;
  /** Tickets completed in the period, and in the same span of the period before. */
  completed: number;
  previousCompleted: number;
};

export type PmsDashboardReportArgs = {
  filters: PmsDashboardFilters;
  period: PmsDashboardPeriod;
  /** A bucket key (2026-Q4, 2026-10, 2026-W42, 2026); empty for the current one. */
  picked: string;
};

/** One shown period of the volume chart: new tickets in total, per type and per priority value, and completions. */
export type PmsDashboardReportTrend = {
  bucket: string;
  created: number;
  completed: number;
  types: Record<PmsTicketType, number>;
  priorities: Record<string, number>;
};

/** A `ticketpriorities` value of the priority chart; empty value for tickets without one. */
export type PmsDashboardPrioritySeries = { value: string; label: string; color: string | null };

/** Bug tickets of the picked period under one error origin or cause; empty value when not recorded. */
export type PmsDashboardBugRow = { value: string; label: string; count: number };

/** Where the signed-in employee stands by completions in the team, when the filters pick them. */
export type PmsDashboardStanding =
  | { top: true }
  | {
      top: false;
      /** The next employee ahead, their rank and the tickets between. */
      name: string;
      rank: number;
      behind: number;
      /** Tickets to the top 3 when the next one ahead is outside it; null otherwise. */
      behindTop3: number | null;
    };

export type PmsDashboardReport = {
  scope: PmsDashboardScope;
  frame: PmsDashboardReportFrame;
  created: number;
  previousCreated: number;
  open: number;
  overdue: number;
  completed: number;
  previousCompleted: number;
  trend: PmsDashboardReportTrend[];
  /** Priority chart series, bottom first: most urgent picklist value first, unknown ones after. */
  priorities: PmsDashboardPrioritySeries[];
  groups: Record<PmsDashboardReportGroup, PmsDashboardReportRow[]>;
  /** Most first, not recorded last. */
  bugs: Record<PmsBugGroup, PmsDashboardBugRow[]>;
  standing: PmsDashboardStanding | null;
};

/** The tickets behind one count of the report. */
export type PmsDashboardDrillArgs = {
  filters: PmsDashboardFilters;
  source: "created" | "completed";
  bucket: string;
  /** Same-span cutoff of a previous period; empty for the whole period. */
  until: string;
  /** Created tickets only: where they stand now; empty for all. */
  state: "" | "done" | "open" | "overdue";
  /** A breakdown row, or (created tickets only) a bug error origin or cause. */
  group: PmsDashboardReportGroup | PmsBugGroup | "";
  key: string;
  page: number;
};

export type PmsDashboardDrill = {
  rows: { id: string; number: string; title: string; status: string; project: string }[];
  total: number;
  page: number;
  pageSize: number;
};
