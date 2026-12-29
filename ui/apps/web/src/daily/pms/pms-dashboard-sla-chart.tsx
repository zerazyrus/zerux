import { useState } from "react";
import { cn } from "~/lib/utils";
import { pmsText } from "./pms-text";
import { storedChoice } from "./pms-store";
import {
  bucketLabel,
  ChartBar,
  ChartColumn,
  LegendKey,
  ReportSection,
  ReportTabs,
} from "./pms-dashboard-report-parts";
import { SLA_BAR_COLORS, slaRate, slaStepLabel } from "./pms-dashboard-sla-parts";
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
    <div className="flex h-44 items-end gap-1">
      {data.trend.map((entry) => {
        const tip =
          mode === "result"
            ? pmsText("{{period}}: {{met}} met, {{over}} over SLA", {
                period: bucketLabel(entry.bucket),
                met: entry.total - entry.over,
                over: entry.over,
              })
            : pmsText(
                "{{period}}: {{total}} tickets, late reception {{reception}}, verification {{verification}}, processing {{processing}}, over SLA {{over}}",
                {
                  period: bucketLabel(entry.bucket),
                  total: entry.total,
                  ...entry.late,
                  over: entry.over,
                },
              );
        return (
          <ChartColumn
            key={entry.bucket}
            bucket={entry.bucket}
            picked={picked}
            title={tip}
            onPick={onPick}
          >
            {mode === "result" ? (
              <ChartBar
                label={entry.total ? `${slaRate(entry.total, entry.over)}%` : ""}
                percent={(entry.total / max) * 100}
              >
                <span
                  className={SLA_BAR_COLORS.over}
                  style={{ height: entry.total ? `${(entry.over / entry.total) * 100}%` : 0 }}
                />
                <span className={cn("flex-1", SLA_BAR_COLORS.met)} />
              </ChartBar>
            ) : (
              [
                ...PMS_SLA_STEPS.map((step) => ({ key: step, value: entry.late[step] })),
                { key: "over" as const, value: entry.over },
              ].map(({ key, value }) => (
                <ChartBar
                  key={key}
                  label={value ? String(value) : ""}
                  percent={(value / max) * 100}
                >
                  <span className={cn("h-full", SLA_BAR_COLORS[key])} />
                </ChartBar>
              ))
            )}
          </ChartColumn>
        );
      })}
    </div>
  );
}

/** The chart with its mode switch and legend; the mode is remembered. */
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
    <ReportSection
      head={
        <>
          <ReportTabs
            value={chartMode}
            options={[
              { value: "result", label: pmsText("Met / Over SLA") },
              { value: "steps", label: pmsText("Late steps") },
            ]}
            onChange={(next) => {
              localStorage.setItem(CHART_KEY, next);
              setChartMode(next);
            }}
          />
          <div className="ml-auto flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-muted-foreground">
            {(chartMode === "result"
              ? [
                  {
                    color: SLA_BAR_COLORS.met,
                    label: pmsText("Met SLA"),
                  },
                ]
              : PMS_SLA_STEPS.map((step) => ({
                  color: SLA_BAR_COLORS[step],
                  label: slaStepLabel(step),
                }))
            )
              .concat({
                color: SLA_BAR_COLORS.over,
                label: pmsText("Over SLA"),
              })
              .map((entry) => (
                <LegendKey key={entry.label} label={entry.label} className={entry.color} />
              ))}
          </div>
        </>
      }
    >
      <SlaChart data={data} mode={chartMode} onPick={onPick} />
    </ReportSection>
  );
}
