import { useCallback, useEffect, useState } from "react";
import { ToggleGroup, ToggleGroupItem } from "../ui/controls";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import { PmsPicker } from "./pms-picker";
import { bucketLabel, periodLabel } from "./pms-dashboard-report-parts";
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
      return translate("dashboard.viewVolume", "Intake & completion");
    case "sla":
      return translate("dashboard.viewSla", "SLA compliance");
    case "kpi":
      return translate("dashboard.viewKpi", "Ticket KPI ranking");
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
      <div className="flex flex-wrap items-center gap-2 px-4 pt-3">
        <ToggleGroup
          type="single"
          value={period}
          onValueChange={(value) => {
            const next = PERIODS.find((entry) => entry === value);
            if (next) {
              localStorage.setItem(PERIOD_KEY, next);
              setPeriod(next);
              setPicked("");
            }
          }}
          aria-label={translate("period.label", "Period")}
          variant="outline"
          size="sm"
        >
          {PERIODS.map((entry) => (
            <ToggleGroupItem key={entry} value={entry}>
              {periodLabel(entry)}
            </ToggleGroupItem>
          ))}
        </ToggleGroup>
        {shownFrame ? (
          <>
            <PmsPicker
              value={shownFrame.picked}
              onChange={setPicked}
              options={shownFrame.buckets
                .toReversed()
                .map((bucket) => ({ value: bucket, label: bucketLabel(bucket) }))}
              ariaLabel={periodLabel(period)}
              className="w-32 text-xs"
            />
            <span className="text-xs text-muted-foreground">
              {shownFrame.cutoff
                ? translate("dashReport.compare", "{{picked}} vs the same span of {{previous}}", {
                    picked: bucketLabel(shownFrame.picked),
                    previous: bucketLabel(shownFrame.previous),
                  })
                : translate("dashboard.compareWhole", "{{picked}} vs {{previous}}", {
                    picked: bucketLabel(shownFrame.picked),
                    previous: bucketLabel(shownFrame.previous),
                  })}
            </span>
          </>
        ) : null}
      </div>
      <div
        role="tablist"
        aria-label={translate("dashboard.reportViews", "Report view")}
        className="mx-4 mt-3 flex items-center gap-4 border-b border-border/50 text-xs"
      >
        {PMS_DASHBOARD_REPORT_VIEWS.map((entry) => (
          <button
            key={entry}
            type="button"
            role="tab"
            aria-selected={entry === view}
            onClick={() => {
              localStorage.setItem(VIEW_KEY, entry);
              setView(entry);
            }}
            className={cn(
              "-mb-px border-b-2 py-2 transition",
              entry === view
                ? "border-foreground font-medium text-foreground"
                : "border-transparent text-muted-foreground hover:text-foreground",
            )}
          >
            {viewLabel(entry)}
          </button>
        ))}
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
