import { useCallback, useEffect, useState } from "react";
import { pmsText } from "./pms-text";
import { PmsPicker } from "./pms-picker";
import { bucketLabel, periodLabel, ReportTabs } from "./pms-dashboard-report-parts";
import { PmsDashboardKpiReport } from "./pms-dashboard-kpi-report";
import { PmsDashboardSlaReport } from "./pms-dashboard-sla-report";
import { PmsDashboardVolumeReport } from "./pms-dashboard-volume-report";
import type { PmsDashboardReportViewProps } from "./pms-dashboard-report-view-props";
import { storedChoice, usePmsStore } from "./pms-store";
import type { PmsItem } from "./pms-types";
import {
  PMS_DASHBOARD_REPORT_VIEWS,
  type PmsDashboardFilters,
  type PmsDashboardPeriod,
  type PmsDashboardReportFrame,
  type PmsDashboardReportView as ReportView,
  type PmsDashboardScope,
} from "./pms-dashboard-types";

const PERIOD_KEY = "zerux:pms:reportPeriod";
const VIEW_KEY = "zerux:pms:reportView";
const PERIODS: PmsDashboardPeriod[] = ["week", "month", "quarter", "year"];

function viewLabel(view: ReportView): string {
  switch (view) {
    case "volume":
      return pmsText("Intake & completion");
    case "sla":
      return pmsText("SLA compliance");
    case "kpi":
      return pmsText("Ticket KPI ranking");
  }
}

/** "Báo cáo" of the Ticket Dashboard: one shared period bar over the intake, SLA and KPI views. */
export function PmsDashboardReportView({
  filters,
  onScope,
  onOpen,
  reloadKey,
}: {
  filters: PmsDashboardFilters;
  onScope: (scope: PmsDashboardScope) => void;
  onOpen: (item: PmsItem) => void;
  reloadKey: number;
}) {
  const loadStatusOptions = usePmsStore((s) => s.loadStatusOptions);
  const [period, setPeriod] = useState<PmsDashboardPeriod>(() =>
    storedChoice(PERIOD_KEY, PERIODS, "month"),
  );
  const [view, setView] = useState<ReportView>(() =>
    storedChoice(VIEW_KEY, PMS_DASHBOARD_REPORT_VIEWS, "volume"),
  );
  const [picked, setPicked] = useState("");
  const [frame, setFrame] = useState<PmsDashboardReportFrame | null>(null);

  useEffect(() => {
    void loadStatusOptions("ticket").catch(() => undefined);
  }, [loadStatusOptions]);

  const onLoaded = useCallback(
    (scope: PmsDashboardScope, next: PmsDashboardReportFrame) => {
      setFrame(next);
      onScope(scope);
    },
    [onScope],
  );

  const shownFrame = frame?.period === period ? frame : null;
  const viewProps: PmsDashboardReportViewProps = {
    filters,
    period,
    picked,
    reloadKey,
    onOpen,
    onLoaded,
    onPick: setPicked,
  };

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="flex flex-wrap items-center gap-2 px-5 pt-4 sm:px-6">
        <ReportTabs
          value={view}
          options={PMS_DASHBOARD_REPORT_VIEWS.map((entry) => ({
            value: entry,
            label: viewLabel(entry),
          }))}
          onChange={(next) => {
            localStorage.setItem(VIEW_KEY, next);
            setView(next);
          }}
          ariaLabel={pmsText("Report view")}
        />
        <ReportTabs
          value={period}
          options={PERIODS.map((entry) => ({ value: entry, label: periodLabel(entry) }))}
          onChange={(next) => {
            localStorage.setItem(PERIOD_KEY, next);
            setPeriod(next);
            setPicked("");
          }}
          ariaLabel={pmsText("Period")}
        />
        {shownFrame ? (
          <>
            <PmsPicker
              value={shownFrame.picked}
              onChange={setPicked}
              options={shownFrame.buckets
                .toReversed()
                .map((bucket) => ({ value: bucket, label: bucketLabel(bucket) }))}
              ariaLabel={periodLabel(period)}
              className="w-36"
            />
            <span className="text-xs text-muted-foreground">
              {shownFrame.cutoff
                ? pmsText("{{picked}} vs the same span of {{previous}}", {
                    picked: bucketLabel(shownFrame.picked),
                    previous: bucketLabel(shownFrame.previous),
                  })
                : pmsText("{{picked}} vs {{previous}}", {
                    picked: bucketLabel(shownFrame.picked),
                    previous: bucketLabel(shownFrame.previous),
                  })}
            </span>
          </>
        ) : null}
      </div>
      {view === "volume" ? (
        <PmsDashboardVolumeReport {...viewProps} />
      ) : view === "sla" ? (
        <PmsDashboardSlaReport {...viewProps} />
      ) : (
        <PmsDashboardKpiReport {...viewProps} />
      )}
    </div>
  );
}
