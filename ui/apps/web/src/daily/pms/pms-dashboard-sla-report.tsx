import { Spinner } from "~/components/ui/spinner";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { pms } from "./pms-api";
import { cn } from "~/lib/utils";
import { pmsText } from "./pms-text";
import { pmsErrorText, usePmsStore } from "./pms-store";
import {
  bucketLabel,
  Change,
  Metric,
  ReportError,
  ReportHeading,
  ReportHint,
} from "./pms-dashboard-report-parts";
import type { PmsDashboardReportViewProps } from "./pms-dashboard-report-view-props";
import { SlaDrillDialog } from "./pms-dashboard-sla-drill";
import { SlaChartPanel } from "./pms-dashboard-sla-chart";
import { slaRate, type SlaDrillRequest, type SlaOpen } from "./pms-dashboard-sla-parts";
import { SlaBoard } from "./pms-dashboard-sla-table";
import { SlaTimePanel, slaTypeLabel } from "./pms-dashboard-sla-time";
import type { PmsDashboardSla, PmsSlaResult } from "./pms-dashboard-sla-types";

/** Báo cáo → SLA: completed SLA tickets met or over their standard time, per step, period, breakdown and reason. */
export function PmsDashboardSlaReport({
  filters,
  period,
  picked,
  reloadKey,
  onOpen,
  onLoaded,
  onPick,
}: PmsDashboardReportViewProps) {
  const loadStatusOptions = usePmsStore((s) => s.loadStatusOptions);
  const [data, setData] = useState<PmsDashboardSla | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [drill, setDrill] = useState<SlaDrillRequest | null>(null);
  const latestRequest = useRef(0);
  // The parent may pass a new callback each render; a reload should only follow the inputs.
  const loaded = useEffectEvent(onLoaded);

  useEffect(() => {
    void loadStatusOptions("ticket").catch(() => undefined);
  }, [loadStatusOptions]);

  useEffect(() => {
    const request = ++latestRequest.current;
    setLoading(true);
    setError(null);
    pms
      .dashboardSla({ filters, period, picked })
      .then((next) => {
        if (request === latestRequest.current) {
          setData(next);
          loaded(next.scope, next.frame);
        }
      })
      .catch((err: unknown) => request === latestRequest.current && setError(pmsErrorText(err)))
      .finally(() => request === latestRequest.current && setLoading(false));
  }, [filters, period, picked, reloadKey]);

  const shown = data?.frame.period === period ? data : null;
  const pickedLabel = shown ? bucketLabel(shown.frame.picked) : "";
  const open: SlaOpen = (query, label, step) => {
    if (shown) {
      setDrill({
        query: { source: "sla", bucket: shown.frame.picked, ...query },
        title: `${label} · ${pickedLabel}`,
        step,
      });
    }
  };
  const openResult = (result: PmsSlaResult | "", label: string): void =>
    open({ result, step: "", group: "", key: "" }, label);

  const metrics = (sla: PmsDashboardSla) => {
    const { total, over, previousTotal, previousOver, stepped, allSteps, metLate } = sla.summary;
    const previous = (value: number | string): string =>
      sla.frame.cutoff
        ? pmsText("Same span before: {{value}}", {
            value,
          })
        : pmsText("Previous: {{value}}", { value });
    const share = (count: number): string =>
      stepped
        ? pmsText("{{percent}}% of tickets", {
            percent: (Math.round((count / stepped) * 1000) / 10).toLocaleString("vi-VN"),
          })
        : "-";
    const previousRate = slaRate(previousTotal, previousOver);
    const totalTitle = pmsText("Tickets with SLA");
    const metTitle = pmsText("Met SLA");
    const overTitle = pmsText("Over SLA");
    const allStepsTitle = pmsText("All 3 steps kept");
    const metLateTitle = pmsText("SLA met, step late");
    return (
      <div className="grid grid-cols-2 gap-x-6 gap-y-3 md:grid-cols-3 lg:grid-cols-6">
        <Metric
          title={totalTitle}
          value={String(total)}
          note={previous(previousTotal)}
          onClick={total ? () => openResult("", totalTitle) : undefined}
        >
          <Change now={total} before={previousTotal} />
        </Metric>
        <Metric
          title={metTitle}
          value={String(total - over)}
          tone="text-info-foreground"
          note={previous(previousTotal - previousOver)}
          onClick={total - over ? () => openResult("met", metTitle) : undefined}
        >
          <Change now={total - over} before={previousTotal - previousOver} />
        </Metric>
        <Metric
          title={overTitle}
          value={String(over)}
          tone="text-destructive-foreground"
          note={previous(previousOver)}
          onClick={over ? () => openResult("over", overTitle) : undefined}
        >
          <Change now={over} before={previousOver} />
        </Metric>
        <Metric
          title={pmsText("Met rate")}
          value={total ? `${slaRate(total, over)}%` : "-"}
          tone="text-info-foreground"
          note={previous(previousTotal ? `${previousRate}%` : "-")}
        />
        <Metric
          title={allStepsTitle}
          value={String(allSteps)}
          tone="text-info-foreground"
          note={share(allSteps)}
          onClick={allSteps ? () => openResult("all_steps", allStepsTitle) : undefined}
        />
        <Metric
          title={metLateTitle}
          value={String(metLate)}
          note={share(metLate)}
          onClick={metLate ? () => openResult("met_late", metLateTitle) : undefined}
        />
      </div>
    );
  };

  return (
    <div className="flex flex-col gap-3 px-5 pt-5 pb-6 sm:px-6">
      <div className="flex flex-wrap items-center gap-2">
        <ReportHeading>{pmsText("Completed SLA tickets")}</ReportHeading>
        <ReportHint
          text={pmsText(
            "Tickets with an SLA category completed in the period: met when done within the SLA time, over when past it",
          )}
        />
        {loading ? <Spinner size="md" tone="muted" /> : null}
        <span className="ml-auto text-xs text-muted-foreground">{pickedLabel}</span>
      </div>
      {error ? <ReportError text={error} /> : null}
      {shown ? (
        <div className={cn("flex flex-col gap-6 transition-opacity", loading && "opacity-60")}>
          {metrics(shown)}
          <SlaTimePanel
            data={shown}
            open={open}
            onOpenType={(type) =>
              setDrill({
                query: {
                  source: "completed",
                  bucket: shown.frame.picked,
                  group: type === "all" ? "" : "type",
                  key: type === "all" ? "" : type,
                },
                title: `${slaTypeLabel(type)} · ${pickedLabel}`,
              })
            }
          />
          <SlaChartPanel data={shown} onPick={onPick} />
          <SlaBoard data={shown} open={open} />
        </div>
      ) : null}
      <SlaDrillDialog
        request={drill}
        filters={filters}
        onClose={() => setDrill(null)}
        onOpen={onOpen}
      />
    </div>
  );
}
