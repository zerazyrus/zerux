import { type ReactNode } from "react";
import { Rocket, Trophy } from "lucide-react";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import { bucketLabel, typeLabel } from "./pms-dashboard-report-parts";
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
  support: "bg-callout-note",
  request: "bg-amber-500",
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
    label: priority.label || translate("dashboard.emptyValue", "(empty)"),
    className: priority.color ? "" : "bg-muted-foreground/40",
    color: priority.color,
    count: (entry) => entry.priorities[priority.value] ?? 0,
  }));
}

export function SeriesKey({ series }: { series: StackSeries }) {
  return (
    <span className="flex items-center gap-1">
      <span
        className={cn("size-2 rounded-sm", series.className)}
        style={series.color ? { backgroundColor: series.color } : undefined}
      />
      {series.label}
    </span>
  );
}

/** One column per shown period; clicking one picks it for the whole report. */
function ChartColumn({
  entry,
  picked,
  title,
  onPick,
  children,
}: {
  entry: PmsDashboardReportTrend;
  picked: string;
  title: string;
  onPick?: ((bucket: string) => void) | undefined;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      title={title}
      onClick={() => onPick?.(entry.bucket)}
      className={cn(
        "flex h-full min-w-0 flex-1 flex-col justify-end rounded-md border border-transparent px-0.5 pt-1 hover:bg-muted/40",
        entry.bucket === picked && "border-dashed border-callout-note/60 bg-callout-note/5",
      )}
    >
      <div className="flex min-h-0 flex-1 items-end justify-center gap-0.5">{children}</div>
      <span
        className={cn(
          "mt-1 truncate text-center text-[10px] text-muted-foreground",
          entry.bucket === picked && "font-medium text-callout-note",
        )}
      >
        {bucketLabel(entry.bucket)}
      </span>
    </button>
  );
}

function Bar({ value, height, children }: { value: number; height: number; children: ReactNode }) {
  return (
    <div className="flex h-full w-full max-w-5 flex-col justify-end">
      <span className="text-center text-[10px] text-muted-foreground tabular-nums">
        {value || ""}
      </span>
      <div className="flex w-full flex-col" style={{ height: `${height}%` }}>
        {children}
      </div>
    </div>
  );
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
          entry={entry}
          picked={picked}
          onPick={onPick}
          title={translate(
            "dashboard.chartTip",
            "{{period}}: {{created}} created, {{completed}} completed",
            { period: bucketLabel(entry.bucket), ...entry },
          )}
        >
          {[
            { value: entry.created, color: "bg-muted-foreground/40" },
            { value: entry.completed, color: "bg-callout-note" },
          ].map(({ value, color }) => (
            <Bar key={color} value={value} height={(value / max) * 85}>
              <div className={cn("h-full w-full rounded-t-sm", color)} />
            </Bar>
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
          entry={entry}
          picked={picked}
          onPick={onPick}
          title={`${bucketLabel(entry.bucket)}: ${series.map((part) => `${part.label} ${part.count(entry)}`).join(", ")}`}
        >
          <Bar value={entry.created} height={(entry.created / max) * 85}>
            <div className="flex h-full w-full flex-col overflow-hidden rounded-t-sm">
              {series.toReversed().map((part) => (
                <div
                  key={part.key}
                  className={cn("w-full", part.className)}
                  style={{
                    height: entry.created ? `${(part.count(entry) / entry.created) * 100}%` : 0,
                    ...(part.color ? { backgroundColor: part.color } : {}),
                  }}
                />
              ))}
            </div>
          </Bar>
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
    <div className="min-w-0 rounded-lg border border-border/50">
      <h4 className="border-b border-border/50 px-3 py-2 text-xs font-medium">{title}</h4>
      {rows.length === 0 ? (
        <p className="px-3 py-4 text-center text-xs text-muted-foreground">
          {translate("dashboard.bugEmpty", "No bug ticket in the period")}
        </p>
      ) : (
        <div className="flex flex-col py-1">
          {rows.map((row) => {
            const label =
              row.value === "" ? translate("dashboard.notRecorded", "Not recorded") : row.label;
            return (
              <button
                key={row.value}
                type="button"
                onClick={() => onOpen({ ...row, label })}
                className="flex items-center gap-2 px-3 py-1.5 text-left text-xs hover:bg-muted/40"
              >
                <span
                  className={cn(
                    "w-40 shrink-0 truncate",
                    row.value === "" && "text-muted-foreground italic",
                  )}
                  title={label}
                >
                  {label}
                </span>
                <div className="h-1.5 min-w-0 flex-1 rounded-full bg-muted/60">
                  <div
                    className="h-1.5 rounded-full bg-destructive/70"
                    style={{ width: `${(row.count / max) * 100}%` }}
                  />
                </div>
                <span className="w-8 text-right font-medium tabular-nums">{row.count}</span>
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
    <p className="flex items-center gap-2 border-b border-border/50 bg-status-warning-background px-3 py-2 text-xs text-status-warning-text">
      <Icon className="size-3.5 shrink-0" />
      {standing.top
        ? translate("dashboard.cheerTop", "Congratulations, you are top 1! Keep up the great work!")
        : standing.behindTop3 === null
          ? translate(
              "dashboard.cheerNear",
              "You are {{behind}} tickets behind {{name}} (Top {{rank}}). Keep going!",
              standing,
            )
          : translate(
              "dashboard.cheer",
              "You are {{behind}} tickets behind {{name}} (Top {{rank}}) and {{behindTop3}} tickets from the top 3. Keep going!",
              standing,
            )}
    </p>
  );
}
