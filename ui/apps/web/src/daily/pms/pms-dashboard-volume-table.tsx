import { ArrowDown } from "lucide-react";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import { groupLabel, type DrillQuery } from "./pms-dashboard-report-parts";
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
    <button
      type="button"
      onClick={onClick}
      className={cn("tabular-nums underline-offset-2 hover:underline", className)}
    >
      {value}
    </button>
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
        <button
          type="button"
          onClick={() => onSort(column)}
          className={cn(
            "inline-flex items-center gap-0.5 hover:text-foreground",
            sort === column && "font-medium text-foreground",
          )}
        >
          {label}
          {sort === column ? <ArrowDown className="size-3" /> : null}
        </button>
      ) : (
        label
      )}
    </th>
  );
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-xs">
        <thead className="text-muted-foreground">
          <tr className="border-b border-border/50">
            <th className="px-3 py-2 text-left font-medium" rowSpan={2}>
              {groupLabel(group)}
            </th>
            <th className="border-l border-border/50 px-3 pt-2 font-medium" colSpan={5}>
              {translate("dashReport.createdInPeriod", "Created in the period")}
            </th>
            <th className="border-l border-border/50 px-3 pt-2 font-medium" colSpan={2}>
              {translate("dashReport.completedInPeriod", "Completed in the period")}
            </th>
            <th className="border-l border-border/50 px-3 py-2 font-medium" rowSpan={2}>
              {translate("dashReport.backlog", "Backlog change")}
            </th>
          </tr>
          <tr className="border-b border-border/50 [&>th]:px-3 [&>th]:py-1.5 [&>th]:text-right [&>th]:font-normal">
            {head("created", translate("dashReport.total", "Total"), "border-l border-border/50")}
            {head("done", titles.done)}
            {head("open", translate("dashReport.stillOpen", "Open"))}
            {head("overdue", titles.overdue)}
            {head("rate", translate("dashReport.doneRate", "Done rate"))}
            {head(
              "completed",
              translate("dashReport.tickets", "Tickets"),
              "border-l border-border/50",
            )}
            {head("change", translate("dashReport.vsBefore", "± before"))}
          </tr>
        </thead>
        <tbody className="divide-y divide-border/50">
          {rows.map((row) => {
            const rate = row.created ? Math.round((row.done / row.created) * 100) : 0;
            const delta = row.completed - row.previousCompleted;
            const backlog = row.created - row.completed;
            return (
              <tr key={row.key} className="[&>td]:px-3 [&>td]:py-2 [&>td]:text-right">
                <td className="max-w-64 truncate !text-left">{rowLabel(row)}</td>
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
                    className="text-status-warning-text"
                    onClick={() => open("created", "open", titles.open, row)}
                  />
                </td>
                <td>
                  <Num
                    value={row.overdue}
                    className="text-destructive"
                    onClick={() => open("created", "overdue", titles.overdue, row)}
                  />
                </td>
                <td>
                  <div className="flex items-center justify-end gap-2">
                    <div className="h-1.5 w-16 rounded-full bg-muted/60">
                      <div
                        className="h-1.5 rounded-full bg-callout-note"
                        style={{ width: `${rate}%` }}
                      />
                    </div>
                    <span className="w-8 tabular-nums">{rate}%</span>
                  </div>
                </td>
                <td className="border-l border-border/50">
                  <Num
                    value={row.completed}
                    className="font-medium text-callout-note"
                    onClick={() => open("completed", "", titles.completed, row)}
                  />
                </td>
                <td
                  className={cn(
                    "tabular-nums",
                    delta > 0 ? "text-status-success" : delta < 0 && "text-destructive",
                  )}
                >
                  {delta > 0 ? `+${delta}` : delta}
                </td>
                <td
                  className="border-l border-border/50"
                  title={translate(
                    "dashReport.backlogHint",
                    "{{created}} created, {{completed}} completed",
                    row,
                  )}
                >
                  <div className="flex items-center justify-end gap-2">
                    {flowMax ? (
                      <div className="flex w-20 flex-col gap-0.5">
                        {[
                          { value: row.created, color: "bg-muted-foreground/40" },
                          { value: row.completed, color: "bg-callout-note" },
                        ].map(({ value, color }) => (
                          <div key={color} className="h-1.5 rounded-full bg-muted/60">
                            <div
                              className={cn("h-1.5 rounded-full", color)}
                              style={{ width: `${(value / flowMax) * 100}%` }}
                            />
                          </div>
                        ))}
                      </div>
                    ) : null}
                    <span
                      className={cn(
                        "w-8 tabular-nums",
                        backlog > 0 ? "text-destructive" : backlog < 0 && "text-status-success",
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
      {rows.length === 0 ? (
        <p className="px-4 py-6 text-center text-sm text-muted-foreground">
          {translate("empty", "Nothing here.")}
        </p>
      ) : null}
    </div>
  );
}
