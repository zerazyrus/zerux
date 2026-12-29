import { Rocket, Trophy } from "lucide-react";
import { cn } from "~/lib/utils";
import { pmsText } from "./pms-text";
import {
  bucketLabel,
  ChartBar,
  ChartColumn,
  FOCUS_RING,
  Meter,
  ReportEmpty,
  typeLabel,
} from "./pms-dashboard-report-parts";
import {
  PMS_TICKET_TYPES,
  type PmsDashboardBugRow,
  type PmsDashboardPrioritySeries,
  type PmsDashboardReportTrend,
  type PmsDashboardStanding,
  type PmsTicketType,
} from "./pms-dashboard-types";

export const CHART_MODES = ["flow", "type", "priority"] as const;
export type ChartMode = (typeof CHART_MODES)[number];

/** One stacked part of a column: a class color or the picklist's own color. */
export type StackSeries = {
  key: string;
  label: string;
  className: string;
  color: string | null;
  count: (entry: PmsDashboardReportTrend) => number;
};

const TYPE_COLORS: Record<PmsTicketType, string> = {
  bug: "bg-destructive/80",
  support: "bg-info",
  request: "bg-warning",
  other: "bg-muted-foreground/40",
};

export function typeSeries(): StackSeries[] {
  return PMS_TICKET_TYPES.map((type) => ({
    key: type,
    label: typeLabel(type),
    className: TYPE_COLORS[type],
    color: null,
    count: (entry) => entry.types[type],
  }));
}

export function prioritySeries(priorities: PmsDashboardPrioritySeries[]): StackSeries[] {
  return priorities.map((priority) => ({
    key: priority.value,
    label: priority.label || pmsText("(empty)"),
    className: priority.color ? "" : "bg-muted-foreground/40",
    color: priority.color,
    count: (entry) => entry.priorities[priority.value] ?? 0,
  }));
}

/** Created next to completed per shown period, on the scale of the largest of both. */
export function FlowChart({
  trend,
  picked,
  onPick,
}: {
  trend: PmsDashboardReportTrend[];
  picked: string;
  onPick?: ((bucket: string) => void) | undefined;
}) {
  const max = Math.max(1, ...trend.flatMap((entry) => [entry.created, entry.completed]));
  return (
    <div className="flex h-44 items-end gap-1">
      {trend.map((entry) => (
        <ChartColumn
          key={entry.bucket}
          bucket={entry.bucket}
          picked={picked}
          onPick={onPick}
          title={pmsText("{{period}}: {{created}} created, {{completed}} completed", {
            period: bucketLabel(entry.bucket),
            ...entry,
          })}
        >
          {[
            { value: entry.created, color: "bg-muted-foreground/40" },
            { value: entry.completed, color: "bg-info" },
          ].map(({ value, color }) => (
            <ChartBar key={color} label={value ? String(value) : ""} percent={(value / max) * 100}>
              <span className={cn("h-full w-full", color)} />
            </ChartBar>
          ))}
        </ChartColumn>
      ))}
    </div>
  );
}

/** New tickets per shown period stacked by series (first at the bottom), on the scale of the busiest period. */
export function StackChart({
  trend,
  series,
  picked,
  onPick,
}: {
  trend: PmsDashboardReportTrend[];
  series: StackSeries[];
  picked: string;
  onPick?: ((bucket: string) => void) | undefined;
}) {
  const max = Math.max(1, ...trend.map((entry) => entry.created));
  return (
    <div className="flex h-44 items-end gap-1">
      {trend.map((entry) => (
        <ChartColumn
          key={entry.bucket}
          bucket={entry.bucket}
          picked={picked}
          onPick={onPick}
          title={`${bucketLabel(entry.bucket)}: ${series.map((part) => `${part.label} ${part.count(entry)}`).join(", ")}`}
        >
          <ChartBar
            label={entry.created ? String(entry.created) : ""}
            percent={(entry.created / max) * 100}
          >
            {series.toReversed().map((part) => (
              <span
                key={part.key}
                className={cn("w-full", part.className)}
                style={{
                  height: entry.created ? `${(part.count(entry) / entry.created) * 100}%` : 0,
                  ...(part.color ? { backgroundColor: part.color } : {}),
                }}
              />
            ))}
          </ChartBar>
        </ChartColumn>
      ))}
    </div>
  );
}

/** Bug tickets of the picked period per error origin or cause, each a bar against the most frequent. */
export function BugList({
  title,
  rows,
  onOpen,
}: {
  title: string;
  rows: PmsDashboardBugRow[];
  onOpen: (row: PmsDashboardBugRow) => void;
}) {
  const max = Math.max(1, ...rows.map((row) => row.count));
  return (
    <div className="flex min-w-0 flex-col gap-1">
      <h4 className="text-xs text-muted-foreground">{title}</h4>
      {rows.length === 0 ? (
        <ReportEmpty text={pmsText("No bug ticket in the period")} />
      ) : (
        <div className="-mx-2 flex flex-col">
          {rows.map((row) => {
            const label = row.value === "" ? pmsText("Not recorded") : row.label;
            return (
              <button
                key={row.value}
                type="button"
                onClick={() => onOpen({ ...row, label })}
                className={cn(
                  "flex h-7 cursor-pointer items-center gap-3 rounded-md px-2 text-left text-sm transition-colors hover:bg-accent",
                  FOCUS_RING,
                )}
              >
                <span
                  className={cn(
                    "w-40 shrink-0 truncate",
                    row.value === "" && "text-muted-foreground",
                  )}
                  title={label}
                >
                  {label}
                </span>
                <Meter
                  className="min-w-0 flex-1"
                  percent={(row.count / max) * 100}
                  color="bg-destructive/70"
                />
                <span className="w-8 text-right tabular-nums">{row.count}</span>
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}

/** Encouragement for the signed-in employee viewing their own report. */
export function StandingNote({ standing }: { standing: PmsDashboardStanding }) {
  const Icon = standing.top ? Trophy : Rocket;
  return (
    <p className="flex items-center gap-2 text-xs text-warning-foreground">
      <Icon className="size-3.5 shrink-0" />
      {standing.top
        ? pmsText("Congratulations, you are top 1! Keep up the great work!")
        : standing.behindTop3 === null
          ? pmsText(
              "You are {{behind}} tickets behind {{name}} (Top {{rank}}). Keep going!",
              standing,
            )
          : pmsText(
              "You are {{behind}} tickets behind {{name}} (Top {{rank}}) and {{behindTop3}} tickets from the top 3. Keep going!",
              standing,
            )}
    </p>
  );
}
