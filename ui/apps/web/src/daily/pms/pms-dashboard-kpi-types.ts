import type {
  PmsDashboardFilters,
  PmsDashboardReportFrame,
  PmsDashboardScope,
} from "./pms-dashboard-types";

/** Ticket roles that earn KPI turns, in PMS workflow order. */
export const PMS_KPI_ROLES = ["reception", "verification", "processing"] as const;
export type PmsKpiRole = (typeof PMS_KPI_ROLES)[number];
export type PmsKpiHours = "in" | "out";
/** paid = above the monthly quota (KPI turn), threshold = inside the quota, excluded = never counted. */
export type PmsKpiResult = "paid" | "threshold" | "excluded";

/** Turn counters of one person; total = excluded + threshold + paid. */
export type PmsKpiCounts = {
  ticketCount: number;
  totalTurns: number;
  excludedTurns: number;
  thresholdTurns: number;
  paidTurns: number;
};

/** One person of the filtered KPI table; amounts are null when the user may not see them. */
export type PmsDashboardKpiRow = PmsKpiCounts & {
  userId: string;
  name: string;
  /** Department key, empty without one; groups the table. */
  department: string;
  departmentLabel: string;
  /** Paid turns per role, in and out of working hours. */
  paid: Record<PmsKpiHours, Record<PmsKpiRole, number>>;
  kpiAmount: number | null;
};

/** One place of the competition top 20 (competition ranking: equal turns share a rank). */
export type PmsDashboardKpiRankEntry = {
  userId: string;
  name: string;
  departmentLabel: string;
  paidTurns: number;
  rank: number;
  /** Absolute image URL, empty without an avatar. */
  avatar: string;
};

/** The current user's counters under the ticket and role filters. */
export type PmsDashboardKpiMine = PmsKpiCounts & {
  /** 0 without KPI turns among the filtered people. */
  rank: number;
  /** KPI turns still needed to reach the next better rank; 0 when first or unranked. */
  behind: number;
  inHoursTurns: number;
  outHoursTurns: number;
  /** Null when KPI turns are only reported, not paid. */
  kpiAmount: number | null;
};

export type PmsDashboardKpi = {
  scope: PmsDashboardScope;
  frame: PmsDashboardReportFrame;
  /** The bucket the counts belong to. */
  picked: string;
  /** Current PMS user id, to mark them in the ranking. */
  meId: string;
  /** Off while KPI turns are only reported: no amount anywhere. */
  paysReward: boolean;
  /** KPI viewers see everyone's amounts; implies paysReward. */
  canSeeAmounts: boolean;
  /** Most KPI turns first. */
  rows: PmsDashboardKpiRow[];
  ranking: PmsDashboardKpiRankEntry[];
  me: PmsDashboardKpiMine;
};

/** The turns behind one KPI count. */
export type PmsDashboardKpiDrillArgs = {
  filters: PmsDashboardFilters;
  bucket: string;
  page: number;
  /** A person id, empty for everyone; ignored when `mine`. */
  user: string;
  role: PmsKpiRole | "";
  hours: PmsKpiHours | "";
  result: PmsKpiResult | "";
  /** The current user's own turns under the ticket and role filters, whoever is picked. */
  mine: boolean;
};

export type PmsDashboardKpiTurn = {
  id: string;
  number: string;
  title: string;
  status: string;
  project: string;
  company: string;
  userId: string;
  personName: string;
  /** Role label as PMS translates it. */
  role: string;
  /** Moment the turn was judged in or out of hours (Y-m-d H:i:s). */
  moment: string;
  outOfHours: boolean;
  closedAt: string;
  /** Null when hidden from the user. */
  price: number | null;
  result: PmsKpiResult;
  resultLabel: string;
  /** Exclusion reason label, empty when counted. */
  reason: string;
};

export type PmsDashboardKpiDrill = {
  rows: PmsDashboardKpiTurn[];
  total: number;
  page: number;
  pageSize: number;
};
