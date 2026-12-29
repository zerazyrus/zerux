import { useEffect, useRef, useState } from "react";
import { pms } from "./pms-api";
import { Loader2 } from "lucide-react";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import { bucketLabel } from "./pms-dashboard-report-parts";
import type { PmsDashboardReportViewProps } from "./pms-dashboard-report-view-props";
import { KpiBoard } from "./pms-dashboard-kpi-board";
import { KpiDrillDialog, type KpiDrillQuery } from "./pms-dashboard-kpi-drill";
import { KpiHint, type KpiOpen } from "./pms-dashboard-kpi-parts";
import { KpiTable } from "./pms-dashboard-kpi-table";
import { pmsErrorText, usePmsStore } from "./pms-store";
import type { PmsDashboardKpi } from "./pms-dashboard-kpi-types";

/** Report "KPI CS": competition top, the user's own counters and paid ticket turns per person in the picked period. */
export function PmsDashboardKpiReport({
  filters,
  period,
  picked,
  reloadKey,
  onOpen,
  onLoaded,
}: PmsDashboardReportViewProps) {
  const loadStatusOptions = usePmsStore((s) => s.loadStatusOptions);
  const [data, setData] = useState<PmsDashboardKpi | null>(null);
  const [loads, setLoads] = useState(0);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [drill, setDrill] = useState<KpiDrillQuery | null>(null);
  const latestRequest = useRef(0);

  useEffect(() => {
    void loadStatusOptions("ticket").catch(() => undefined);
  }, [loadStatusOptions]);

  useEffect(() => {
    const request = ++latestRequest.current;
    setLoading(true);
    setError(null);
    pms
      .dashboardKpi({ filters, period, picked })
      .then((next) => {
        if (request === latestRequest.current) {
          setData(next);
          setLoads((count) => count + 1);
          onLoaded(next.scope, next.frame);
        }
      })
      .catch((err: unknown) => request === latestRequest.current && setError(pmsErrorText(err)))
      .finally(() => request === latestRequest.current && setLoading(false));
  }, [filters, period, picked, reloadKey, onLoaded]);

  const open: KpiOpen = (label, pick) => {
    if (!data) {
      return;
    }
    setDrill({
      bucket: data.picked,
      user: "",
      role: "",
      hours: "",
      result: "",
      mine: false,
      ...pick,
      title: `${label} · ${bucketLabel(data.picked)}`,
      showPrice: data.canSeeAmounts || (data.paysReward && pick.mine === true),
    });
  };

  return (
    <section className="rounded-lg border border-border/50">
      <div className="flex items-center gap-2 border-b border-border/50 px-3 py-2 text-xs">
        <h3 className="font-medium">{translate("dashboard.kpi.title", "Ticket KPI")}</h3>
        <KpiHint
          text={translate(
            "dashboard.kpi.hint",
            "Counts Closed tickets whose processing finished in the picked period. Each role (Reception / Verification / Processing) has its own monthly base quota per person; turns above it count for KPI, in or out of hours. The quota always counts every ticket of the month; the company, project, department, employee and role filters only hide turns. Click a count to list its turns.",
          )}
        />
        {loading ? <Loader2 className="size-3.5 animate-spin text-muted-foreground" /> : null}
        <span className="ml-auto text-muted-foreground">
          {data ? bucketLabel(data.picked) : ""}
        </span>
      </div>
      {error ? <p className="px-3 py-3 text-xs break-words text-destructive">{error}</p> : null}
      {data === null && !error ? (
        <div className="flex justify-center py-8">
          <Loader2 className="size-4 animate-spin text-muted-foreground" />
        </div>
      ) : null}
      {data ? (
        <div className={cn(loading && "opacity-60")}>
          <div className="p-3">
            <KpiBoard data={data} open={open} />
          </div>
          {/* Every load starts the table again at page 1. */}
          <KpiTable key={loads} data={data} open={open} />
        </div>
      ) : null}
      <KpiDrillDialog
        query={drill}
        filters={filters}
        onClose={() => setDrill(null)}
        onOpen={onOpen}
      />
    </section>
  );
}
