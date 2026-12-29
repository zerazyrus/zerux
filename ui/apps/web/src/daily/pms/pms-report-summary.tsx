import { useEffect } from "react";
import { pmsText } from "./pms-text";
import { cn } from "~/lib/utils";
import type { PmsReportPreview } from "./pms-types";
import { PmsStatusBadge } from "./pms-status-label";
import { pmsFormatHours, usePmsStore } from "./pms-store";

export const PMS_DAY_HOURS = 7.5;

// PMS screens are English whatever the app or OS language is.
const WEEKDAY_FORMAT = new Intl.DateTimeFormat("en", { weekday: "short", day: "2-digit" });

/** Logged time behind a report: per day for a week, then each record by project. */
export function PmsReportSummary({ preview }: { preview: PmsReportPreview }) {
  const taskOptions = usePmsStore((s) => s.statusOptions.task);
  const ticketOptions = usePmsStore((s) => s.statusOptions.ticket);
  const loadStatusOptions = usePmsStore((s) => s.loadStatusOptions);
  useEffect(() => {
    void loadStatusOptions("task").catch(() => undefined);
    void loadStatusOptions("ticket").catch(() => undefined);
  }, [loadStatusOptions]);
  const groups = new Map<string, PmsReportPreview["entries"]>();
  for (const entry of preview.entries) {
    const tag = /^\s*\[([^\]]+)\]/.exec(entry.name)?.[1] ?? entry.projectLabel;
    groups.set(tag, [...(groups.get(tag) ?? []), entry]);
  }
  return (
    <div className="flex flex-col gap-6">
      {preview.type === "week" ? (
        <div className="grid grid-cols-4 gap-x-3 gap-y-3 sm:grid-cols-7">
          {Object.entries(preview.perDay).map(([day, hours]) => (
            <div key={day} className="flex min-w-0 flex-col gap-0.5">
              <span className="truncate text-xs text-muted-foreground">
                {WEEKDAY_FORMAT.format(new Date(`${day}T00:00:00`))}
              </span>
              <span
                className={cn(
                  "text-sm font-medium tabular-nums",
                  hours === 0
                    ? "text-muted-foreground"
                    : hours < PMS_DAY_HOURS
                      ? "text-warning-foreground"
                      : "text-foreground",
                )}
              >
                {pmsFormatHours(hours)}
              </span>
            </div>
          ))}
        </div>
      ) : null}
      {[...groups].map(([project, entries]) => (
        <section key={project || "-"} className="flex flex-col gap-1">
          <h4 className="flex items-baseline gap-3 text-sm font-medium text-foreground">
            <span className="min-w-0 flex-1 truncate">{project || pmsText("No project")}</span>
            <span className="text-xs font-normal text-muted-foreground tabular-nums">
              {pmsFormatHours(entries.reduce((sum, entry) => sum + entry.hours, 0))}
            </span>
          </h4>
          {entries.map((entry) => (
            <div
              key={`${entry.module}:${entry.recordId}`}
              className="flex items-start gap-3 border-b border-border/50 py-2 text-sm last:border-b-0"
            >
              <span className="w-11 shrink-0 text-muted-foreground tabular-nums">
                {pmsFormatHours(entry.hours)}
              </span>
              <span className="min-w-0 flex-1">
                <span className="line-clamp-2 text-foreground">{entry.name}</span>
                {entry.notes.length > 0 ? (
                  <span className="mt-0.5 line-clamp-2 text-xs text-muted-foreground">
                    {entry.notes.join(" · ")}
                  </span>
                ) : null}
              </span>
              {entry.status ? (
                <PmsStatusBadge
                  status={entry.status}
                  options={entry.module === "HelpDesk" ? ticketOptions : taskOptions}
                />
              ) : null}
            </div>
          ))}
        </section>
      ))}
    </div>
  );
}
