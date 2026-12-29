import { ArrowDown } from "lucide-react";
import { InlineButton } from "~/components/ui/button";
import { cn } from "~/lib/utils";
import { pmsText } from "./pms-text";
import { groupLabel, Meter, ReportEmpty, type DrillQuery } from "./pms-dashboard-report-parts";
import type { PmsDashboardReportGroup, PmsDashboardReportRow } from "./pms-dashboard-types";

/** Sortable columns of the report table, as Report.js sorts them. */
export const REPORT_COLUMNS = [
  "created",
  "done",
  "open",
  "overdue",
  "rate",
  "completed",
  "change",
] as const;
export type ReportColumn = (typeof REPORT_COLUMNS)[number];

export type ReportTitles = {
  created: string;
  completed: string;
  open: string;
  overdue: string;
  done: string;
};

function Num({
  value,
  onClick,
  className,
}: {
  value: number;
  onClick: () => void;
  className?: string | undefined;
}) {
  return value === 0 ? (
    <span className="text-muted-foreground/50">0</span>
  ) : (
    <InlineButton onClick={onClick} className={cn("font-normal tabular-nums", className)}>
      {value}
    </InlineButton>
  );
}

/** Created/completed per project, category or type in the picked period; every count drills down. */
export function ReportTable({
  group,
  rows,
  rowLabel,
  open,
  titles,
  sort,
  onSort,
  flowMax,
}: {
  group: PmsDashboardReportGroup;
  rows: PmsDashboardReportRow[];
  rowLabel: (row: PmsDashboardReportRow) => string;
  open: (
    source: DrillQuery["source"],
    state: DrillQuery["state"],
    title: string,
    row?: PmsDashboardReportRow,
  ) => void;
  titles: ReportTitles;
  /** With `onSort`, column headers sort the rows. */
  sort?: ReportColumn;
  onSort?: (column: ReportColumn) => void;
  /** Scale of the created/completed bars of the backlog column; the bars show only with it. */
  flowMax?: number;
}) {
  const head = (column: ReportColumn, label: string, className?: string) => (
    <th className={className} aria-sort={sort === column ? "descending" : undefined}>
      {onSort ? (
        <InlineButton
          tone={sort === column ? "default" : "muted"}
          onClick={() => onSort(column)}
          className={cn(sort !== column && "font-normal")}
        >
          {label}
          {sort === column ? <ArrowDown className="size-3.5" /> : null}
        </InlineButton>
      ) : (
        label
      )}
    </th>
  );
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-sm">
        <thead className="text-xs text-muted-foreground">
          <tr className="[&>th]:font-normal">
            <th
              className="border-b border-border py-2 pr-3 pl-2 text-left align-bottom"
              rowSpan={2}
            >
              {groupLabel(group)}
            </th>
            <th className="border-l border-border/50 px-3 pt-2 text-right" colSpan={5}>
              {pmsText("Created in the period")}
            </th>
            <th className="border-l border-border/50 px-3 pt-2 text-right" colSpan={2}>
              {pmsText("Completed in the period")}
            </th>
            <th
              className="border-b border-l border-b-border border-l-border/50 py-2 pr-2 pl-3 text-right align-bottom"
              rowSpan={2}
            >
              {pmsText("Backlog change")}
            </th>
          </tr>
          <tr className="border-b border-border [&>th]:px-3 [&>th]:py-2 [&>th]:text-right [&>th]:font-normal [&>th]:whitespace-nowrap">
            {head("created", pmsText("Total"), "border-l border-border/50")}
            {head("done", titles.done)}
            {head("open", pmsText("Open"))}
            {head("overdue", titles.overdue)}
            {head("rate", pmsText("Done rate"))}
            {head("completed", pmsText("Tickets"), "border-l border-border/50")}
            {head("change", pmsText("± before"))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => {
            const rate = row.created ? Math.round((row.done / row.created) * 100) : 0;
            const delta = row.completed - row.previousCompleted;
            const backlog = row.created - row.completed;
            return (
              <tr
                key={row.key}
                className="border-b border-border/50 text-right transition-colors hover:bg-accent/50 [&>td]:py-2 [&>td]:pr-3 [&>td]:pl-3 [&>td]:first:pl-2 [&>td]:last:pr-2"
              >
                <td className="max-w-64 truncate text-left">{rowLabel(row)}</td>
                <td className="border-l border-border/50">
                  <Num
                    value={row.created}
                    onClick={() => open("created", "", titles.created, row)}
                  />
                </td>
                <td>
                  <Num value={row.done} onClick={() => open("created", "done", titles.done, row)} />
                </td>
                <td>
                  <Num
                    value={row.open}
                    className="text-warning-foreground"
                    onClick={() => open("created", "open", titles.open, row)}
                  />
                </td>
                <td>
                  <Num
                    value={row.overdue}
                    className="text-destructive-foreground"
                    onClick={() => open("created", "overdue", titles.overdue, row)}
                  />
                </td>
                <td>
                  <div className="flex items-center justify-end gap-2">
                    <Meter className="w-16" percent={rate} color="bg-info" />
                    <span className="w-9 tabular-nums">{rate}%</span>
                  </div>
                </td>
                <td className="border-l border-border/50">
                  <Num
                    value={row.completed}
                    className="text-info-foreground"
                    onClick={() => open("completed", "", titles.completed, row)}
                  />
                </td>
                <td
                  className={cn(
                    "tabular-nums",
                    delta > 0
                      ? "text-success-foreground"
                      : delta < 0 && "text-destructive-foreground",
                  )}
                >
                  {delta > 0 ? `+${delta}` : delta}
                </td>
                <td
                  className="border-l border-border/50"
                  title={pmsText("{{created}} created, {{completed}} completed", row)}
                >
                  <div className="flex items-center justify-end gap-2">
                    {flowMax ? (
                      <div className="flex w-20 flex-col gap-0.5">
                        {[
                          { value: row.created, color: "bg-muted-foreground/40" },
                          { value: row.completed, color: "bg-info" },
                        ].map(({ value, color }) => (
                          <Meter key={color} percent={(value / flowMax) * 100} color={color} />
                        ))}
                      </div>
                    ) : null}
                    <span
                      className={cn(
                        "w-8 tabular-nums",
                        backlog > 0
                          ? "text-destructive-foreground"
                          : backlog < 0 && "text-success-foreground",
                      )}
                    >
                      {backlog > 0 ? `+${backlog}` : backlog}
                    </span>
                  </div>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
      {rows.length === 0 ? <ReportEmpty /> : null}
    </div>
  );
}
