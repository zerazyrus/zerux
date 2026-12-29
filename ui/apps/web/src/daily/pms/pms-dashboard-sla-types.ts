import type {
  PmsDashboardFilters,
  PmsDashboardReportFrame,
  PmsDashboardScope,
} from "./pms-dashboard-types";

/** Steps the SLA report shows, in order (pms2019 `HelpDesk_TicketDashboardSlaSteps_Js::STEPS`). */
export const PMS_SLA_STEPS = ["reception", "verification", "processing"] as const;
export type PmsSlaStep = (typeof PMS_SLA_STEPS)[number];
export type PmsSlaStepCounts = Record<PmsSlaStep, number>;

/** Breakdowns of the SLA table; the person ones are judged on their own step. */
export const PMS_SLA_GROUPS = [
  "sla_category",
  "project",
  "reception",
  "verification",
  "processing",
] as const;
export type PmsSlaGroup = (typeof PMS_SLA_GROUPS)[number];

/** Drill results: all_steps every step kept, met_late SLA met with a step late, stepped / step_kept tickets with step targets / that kept the step. */
export const PMS_SLA_RESULTS = [
  "met",
  "over",
  "all_steps",
  "met_late",
  "stepped",
  "step_kept",
] as const;
export type PmsSlaResult = (typeof PMS_SLA_RESULTS)[number];

/** Ticket types of the processing time table, all last. */
export const PMS_SLA_RESOLUTION_TYPES = ["bug", "support", "request", "other", "all"] as const;
export type PmsSlaResolutionType = (typeof PMS_SLA_RESOLUTION_TYPES)[number];

export type PmsDashboardSlaRow = {
  key: string;
  /** SLA category name, project, or employee name; empty for the row without a user of the role. */
  label: string;
  total: number;
  over: number;
  /** Tickets whose category has step targets. */
  stepped: number;
  late: PmsSlaStepCounts;
  /** Person tabs: median used / target percent of the person's own step. */
  useMedian: number | null;
};

export type PmsDashboardSlaStage = {
  total: number;
  late: number;
  /** Median used / target percent. */
  usePercent: number | null;
  /** Median working minutes past the target of the late tickets. */
  pastMedian: number | null;
};

export type PmsDashboardSlaResolution = {
  type: PmsSlaResolutionType;
  total: number;
  /** Median working days from creation to completion. */
  median: number | null;
  /** Tickets done within 1, 3 and 5 working days. */
  within: { days: number; count: number }[];
};

/** SLA view of the report: completed tickets with an SLA category of the picked period. */
export type PmsDashboardSla = {
  scope: PmsDashboardScope;
  frame: PmsDashboardReportFrame;
  summary: {
    total: number;
    over: number;
    /** The previous period, or its same span while the picked one runs. */
    previousTotal: number;
    previousOver: number;
    stepped: number;
    allSteps: number;
    metLate: number;
    overStepped: number;
  };
  /** One entry per shown period, oldest first. */
  trend: { bucket: string; total: number; over: number; late: PmsSlaStepCounts }[];
  /** Rows sorted as PMS shows them; the row without a project or user stays last. */
  groups: Record<PmsSlaGroup, PmsDashboardSlaRow[]>;
  /** Over-SLA reasons, most first; the empty key (no reason) last. */
  reasons: { key: string; label: string; count: number }[];
  stages: Record<PmsSlaStep, PmsDashboardSlaStage>;
  /** Over-SLA tickets late in each step (counted in every late step), and those late in none. */
  overSteps: { late: PmsSlaStepCounts; none: number };
  resolution: PmsDashboardSlaResolution[];
};

/** The tickets behind one count of the SLA view; `completed` lists every completed ticket (processing time rows). */
export type PmsDashboardSlaDrillQuery =
  | {
      source: "sla";
      bucket: string;
      /** Empty for every SLA ticket. */
      result: PmsSlaResult | "";
      /** Only tickets late in this step (or that kept it, with result step_kept). */
      step: PmsSlaStep | "";
      /** Over-SLA tickets late in this step, '' for late in none; absent for no such filter. */
      overSteps?: PmsSlaStep | "";
      group: PmsSlaGroup | "reason" | "";
      key: string;
    }
  | {
      source: "completed";
      bucket: string;
      group: "type" | "";
      key: string;
    };

export type PmsDashboardSlaDrillArgs = PmsDashboardSlaDrillQuery & {
  filters: PmsDashboardFilters;
  page: number;
};

export type PmsDashboardSlaStepResult = {
  late: Record<PmsSlaStep, boolean>;
  /** Working minutes used in each step. */
  used: PmsSlaStepCounts;
  /** Working minutes of each step target; null for a step without one. */
  target: Record<PmsSlaStep, number | null>;
  /** Working minutes past the step allowance. */
  past: PmsSlaStepCounts;
};

export type PmsDashboardSlaDrillRow = {
  id: string;
  number: string;
  title: string;
  status: string;
  project: string;
  company: string;
  category: string;
  /** Completion time, `YYYY-MM-DD HH:mm`. */
  completed: string;
  slaCategory: string;
  over: boolean;
  steps: PmsDashboardSlaStepResult | null;
};

export type PmsDashboardSlaDrill = {
  rows: PmsDashboardSlaDrillRow[];
  total: number;
  page: number;
  pageSize: number;
};
