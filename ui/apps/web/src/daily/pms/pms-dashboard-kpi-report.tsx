import { Spinner } from "~/components/ui/spinner";
import { useEffect, useRef, useState } from "react";
import { pms } from "./pms-api";
import { cn } from "~/lib/utils";
import { pmsText } from "./pms-text";
import { bucketLabel, ReportError, ReportHeading, ReportHint } from "./pms-dashboard-report-parts";
import type { PmsDashboardReportViewProps } from "./pms-dashboard-report-view-props";
import { KpiBoard } from "./pms-dashboard-kpi-board";
import { KpiDrillDialog, type KpiDrillQuery } from "./pms-dashboard-kpi-drill";
import type { KpiOpen } from "./pms-dashboard-kpi-parts";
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
    <section className="flex flex-col gap-3 px-5 pt-5 pb-6 sm:px-6">
      <div className="flex items-center gap-2">
        <ReportHeading>{pmsText("Ticket KPI")}</ReportHeading>
        <ReportHint
          text={pmsText(
            "Counts Closed tickets whose processing finished in the picked period. Each role (Reception / Verification / Processing) has its own monthly base quota per person; turns above it count for KPI, in or out of hours. The quota always counts every ticket of the month; the company, project, department, employee and role filters only hide turns. Click a count to list its turns.",
          )}
        />
        {loading && data ? <Spinner size="md" tone="muted" /> : null}
        <span className="ml-auto text-xs text-muted-foreground">
          {data ? bucketLabel(data.picked) : ""}
        </span>
      </div>
      {error ? <ReportError text={error} /> : null}
      {data === null && !error ? (
        <div className="flex justify-center py-8">
          <Spinner size="md" tone="muted" />
        </div>
      ) : null}
      {data ? (
        <div className={cn("flex flex-col gap-6 transition-opacity", loading && "opacity-60")}>
          <KpiBoard data={data} open={open} />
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
