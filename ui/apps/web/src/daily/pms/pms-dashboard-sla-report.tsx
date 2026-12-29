import { useEffect, useEffectEvent, useRef, useState, type ReactNode } from "react";
import { pms } from "./pms-api";
import { Loader2 } from "lucide-react";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import { pmsErrorText, usePmsStore } from "./pms-store";
import { bucketLabel, Change } from "./pms-dashboard-report-parts";
import type { PmsDashboardReportViewProps } from "./pms-dashboard-report-view-props";
import { SlaDrillDialog } from "./pms-dashboard-sla-drill";
import { SlaChartPanel } from "./pms-dashboard-sla-chart";
import { SlaHint, slaRate, type SlaDrillRequest, type SlaOpen } from "./pms-dashboard-sla-parts";
import { SlaBoard } from "./pms-dashboard-sla-table";
import { SlaTimePanel, slaTypeLabel } from "./pms-dashboard-sla-time";
import type { PmsDashboardSla, PmsSlaResult } from "./pms-dashboard-sla-types";

/** A KPI card; a non-zero count lists its tickets, the rate card is plain. */
function SlaCard({
  title,
  value,
  note,
  tone,
  onClick,
  children,
}: {
  title: string;
  value: string;
  note: string;
  tone?: string | undefined;
  onClick?: (() => void) | undefined;
  children?: ReactNode;
}) {
  const body = (
    <>
      <div className={cn("truncate text-xs text-muted-foreground", tone)}>{title}</div>
      <div className="mt-1 flex items-baseline">
        <span className={cn("text-2xl font-semibold tabular-nums", tone)}>{value}</span>
        {children}
      </div>
      <div className="mt-0.5 truncate text-2xs text-muted-foreground" title={note}>
        {note}
      </div>
    </>
  );
  return onClick ? (
    <button
      type="button"
      onClick={onClick}
      className="rounded-lg border border-border/50 px-3 py-2.5 text-left transition hover:bg-muted/40"
    >
      {body}
    </button>
  ) : (
    <div className="rounded-lg border border-border/50 px-3 py-2.5">{body}</div>
  );
}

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

  const cards = (sla: PmsDashboardSla) => {
    const { total, over, previousTotal, previousOver, stepped, allSteps, metLate } = sla.summary;
    const previous = (value: number | string): string =>
      sla.frame.cutoff
        ? translate("dashboard.sla.sameSpanNote", "Same span before: {{value}}", {
            value,
          })
        : translate("dashboard.sla.previousNote", "Previous: {{value}}", { value });
    const share = (count: number): string =>
      stepped
        ? translate("dashboard.sla.shareNote", "{{percent}}% of tickets", {
            percent: (Math.round((count / stepped) * 1000) / 10).toLocaleString("vi-VN"),
          })
        : "-";
    const previousRate = slaRate(previousTotal, previousOver);
    const totalTitle = translate("dashboard.sla.total", "Tickets with SLA");
    const metTitle = translate("dashboard.sla.met", "Met SLA");
    const overTitle = translate("dashboard.sla.over", "Over SLA");
    const allStepsTitle = translate("dashboard.sla.allSteps", "All 3 steps kept");
    const metLateTitle = translate("dashboard.sla.metLate", "SLA met, step late");
    return (
      <div className="grid grid-cols-2 gap-2 md:grid-cols-3 2xl:grid-cols-6">
        <SlaCard
          title={totalTitle}
          value={String(total)}
          note={previous(previousTotal)}
          onClick={total ? () => openResult("", totalTitle) : undefined}
        >
          <Change now={total} before={previousTotal} />
        </SlaCard>
        <SlaCard
          title={metTitle}
          value={String(total - over)}
          tone="text-callout-note"
          note={previous(previousTotal - previousOver)}
          onClick={total - over ? () => openResult("met", metTitle) : undefined}
        >
          <Change now={total - over} before={previousTotal - previousOver} />
        </SlaCard>
        <SlaCard
          title={overTitle}
          value={String(over)}
          tone="text-destructive"
          note={previous(previousOver)}
          onClick={over ? () => openResult("over", overTitle) : undefined}
        >
          <Change now={over} before={previousOver} />
        </SlaCard>
        <SlaCard
          title={translate("dashboard.sla.rate", "Met rate")}
          value={total ? `${slaRate(total, over)}%` : "-"}
          tone="text-callout-note"
          note={previous(previousTotal ? `${previousRate}%` : "-")}
        />
        <SlaCard
          title={allStepsTitle}
          value={String(allSteps)}
          tone="text-callout-note"
          note={share(allSteps)}
          onClick={allSteps ? () => openResult("all_steps", allStepsTitle) : undefined}
        />
        <SlaCard
          title={metLateTitle}
          value={String(metLate)}
          note={share(metLate)}
          onClick={metLate ? () => openResult("met_late", metLateTitle) : undefined}
        />
      </div>
    );
  };

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="flex flex-wrap items-center gap-2 px-4 pt-3 text-xs">
        <h3 className="font-medium">{translate("dashboard.sla.title", "Completed SLA tickets")}</h3>
        <SlaHint
          text={translate(
            "dashboard.sla.hint",
            "Tickets with an SLA category completed in the period: met when done within the SLA time, over when past it",
          )}
        />
        {loading ? <Loader2 className="size-4 animate-spin text-muted-foreground" /> : null}
        <span className="ml-auto text-muted-foreground">{pickedLabel}</span>
      </div>
      {error ? <p className="px-4 py-3 text-xs break-words text-destructive">{error}</p> : null}
      {shown ? (
        <div className={cn("flex flex-col gap-4 p-4", loading && "opacity-60")}>
          {cards(shown)}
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
