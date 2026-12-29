import type { PmsItem } from "./pms-types";
import type {
  PmsDashboardFilters,
  PmsDashboardPeriod,
  PmsDashboardReportFrame,
  PmsDashboardScope,
} from "./pms-dashboard-types";

/** Props of one view (Khối lượng, SLA, KPI CS) under the report's shared filters and period bar. */
export type PmsDashboardReportViewProps = {
  filters: PmsDashboardFilters;
  period: PmsDashboardPeriod;
  /** A bucket key; empty for the current period. */
  picked: string;
  reloadKey: number;
  onOpen: (item: PmsItem) => void;
  /** Every load reports the filter choices and the period frame PMS applied, for the shared bars. */
  onLoaded: (scope: PmsDashboardScope, frame: PmsDashboardReportFrame) => void;
  /** Picks a shown period, e.g. from a chart column. */
  onPick: (bucket: string) => void;
};
