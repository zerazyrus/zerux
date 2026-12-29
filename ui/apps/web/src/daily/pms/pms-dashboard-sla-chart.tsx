import { useState } from "react";
import { ToggleGroup, ToggleGroupItem } from "../ui/controls";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import { storedChoice } from "./pms-store";
import { bucketLabel } from "./pms-dashboard-report-parts";
import { SLA_BAR_COLORS, SlaPanel, slaRate, slaStepLabel } from "./pms-dashboard-sla-parts";
import { PMS_SLA_STEPS, type PmsDashboardSla } from "./pms-dashboard-sla-types";

const CHART_KEY = "zerux:pms:slaChart";
const CHART_MODES = ["result", "steps"] as const;
type ChartMode = (typeof CHART_MODES)[number];

/** Met and over SLA per shown period, or the late tickets of each step against over SLA. */
function SlaChart({
  data,
  mode,
  onPick,
}: {
  data: PmsDashboardSla;
  mode: ChartMode;
  onPick: (bucket: string) => void;
}) {
  const picked = data.frame.picked;
  const max = Math.max(
    1,
    ...data.trend.map((entry) =>
      mode === "result"
        ? entry.total
        : Math.max(entry.over, ...PMS_SLA_STEPS.map((step) => entry.late[step])),
    ),
  );
  return (
    <div className="flex h-44 items-end gap-1 p-3">
      {data.trend.map((entry) => {
        const tip =
          mode === "result"
            ? translate("dashboard.sla.chartTip", "{{period}}: {{met}} met, {{over}} over SLA", {
                period: bucketLabel(entry.bucket),
                met: entry.total - entry.over,
                over: entry.over,
              })
            : translate(
                "dashboard.sla.stepChartTip",
                "{{period}}: {{total}} tickets, late reception {{reception}}, verification {{verification}}, processing {{processing}}, over SLA {{over}}",
                {
                  period: bucketLabel(entry.bucket),
                  total: entry.total,
                  ...entry.late,
                  over: entry.over,
                },
              );
        return (
          <button
            type="button"
            key={entry.bucket}
            title={tip}
            onClick={() => onPick(entry.bucket)}
            className={cn(
              "flex h-full min-w-0 flex-1 flex-col justify-end rounded-md border border-transparent px-0.5 pt-1 hover:bg-muted/40",
              entry.bucket === picked && "border-dashed border-callout-note/60 bg-callout-note/5",
            )}
          >
            {mode === "result" ? (
              <div className="flex min-h-0 flex-1 flex-col items-center justify-end">
                <span className="text-center text-3xs text-muted-foreground tabular-nums">
                  {entry.total ? `${slaRate(entry.total, entry.over)}%` : ""}
                </span>
                <div
                  className="flex w-full max-w-8 flex-col overflow-hidden rounded-t-sm"
                  style={{ height: `${(entry.total / max) * 85}%` }}
                >
                  <div
                    className={SLA_BAR_COLORS.over}
                    style={{ height: entry.total ? `${(entry.over / entry.total) * 100}%` : 0 }}
                  />
                  <div className={cn("flex-1", SLA_BAR_COLORS.met)} />
                </div>
              </div>
            ) : (
              <div className="flex min-h-0 flex-1 items-end justify-center gap-0.5">
                {[
                  ...PMS_SLA_STEPS.map((step) => ({ key: step, value: entry.late[step] })),
                  { key: "over" as const, value: entry.over },
                ].map(({ key, value }) => (
                  <div key={key} className="flex h-full w-full max-w-4 flex-col justify-end">
                    <span className="text-center text-3xs text-muted-foreground tabular-nums">
                      {value || ""}
                    </span>
                    <div
                      className={cn("w-full rounded-t-sm", SLA_BAR_COLORS[key])}
                      style={{ height: `${(value / max) * 85}%` }}
                    />
                  </div>
                ))}
              </div>
            )}
            <span
              className={cn(
                "mt-1 truncate text-center text-3xs text-muted-foreground",
                entry.bucket === picked && "font-medium text-callout-note",
              )}
            >
              {bucketLabel(entry.bucket)}
            </span>
          </button>
        );
      })}
    </div>
  );
}

/** Chart panel with its mode switch and legend; the mode is remembered. */
export function SlaChartPanel({
  data,
  onPick,
}: {
  data: PmsDashboardSla;
  onPick: (bucket: string) => void;
}) {
  const [chartMode, setChartMode] = useState<ChartMode>(() =>
    storedChoice(CHART_KEY, CHART_MODES, "result"),
  );
  return (
    <SlaPanel
      head={
        <>
          <ToggleGroup
            type="single"
            value={chartMode}
            onValueChange={(value) => {
              const next = CHART_MODES.find((mode) => mode === value);
              if (next) {
                localStorage.setItem(CHART_KEY, next);
                setChartMode(next);
              }
            }}
            variant="outline"
            size="sm"
          >
            <ToggleGroupItem value="result">
              {translate("dashboard.sla.chartResult", "Met / Over SLA")}
            </ToggleGroupItem>
            <ToggleGroupItem value="steps">
              {translate("dashboard.sla.chartSteps", "Late steps")}
            </ToggleGroupItem>
          </ToggleGroup>
          <div className="ml-auto flex flex-wrap items-center gap-3 text-muted-foreground">
            {(chartMode === "result"
              ? [
                  {
                    color: SLA_BAR_COLORS.met,
                    label: translate("dashboard.sla.met", "Met SLA"),
                  },
                ]
              : PMS_SLA_STEPS.map((step) => ({
                  color: SLA_BAR_COLORS[step],
                  label: slaStepLabel(step),
                }))
            )
              .concat({
                color: SLA_BAR_COLORS.over,
                label: translate("dashboard.sla.over", "Over SLA"),
              })
              .map((entry) => (
                <span key={entry.label} className="flex items-center gap-1">
                  <span className={cn("size-2 rounded-sm", entry.color)} />
                  {entry.label}
                </span>
              ))}
          </div>
        </>
      }
    >
      <SlaChart data={data} mode={chartMode} onPick={onPick} />
    </SlaPanel>
  );
}
