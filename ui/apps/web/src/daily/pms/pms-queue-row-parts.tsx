import { openUrl } from "../open-url";
import { Ban, CalendarCheck, ExternalLink, Users, Zap } from "lucide-react";
import { pmsText } from "./pms-text";
import { Badge } from "~/components/ui/badge";
import { Button } from "~/components/ui/button";
import { SharedTooltipTrigger } from "~/components/ui/shared-tooltip";

import { cn } from "~/lib/utils";
import type { PmsItem } from "./pms-types";
import { PMS_NO_PROJECT, type PmsQueueRow } from "./pms-dashboard-types";

export function pmsProjectLabel(project: string): string {
  return project === PMS_NO_PROJECT ? pmsText("No project") : project;
}

export function priorityLabel(priority: string): string {
  switch (priority) {
    case "Low":
      return pmsText("Low");
    case "Normal":
      return pmsText("Normal");
    case "High":
      return pmsText("High");
    case "Urgent":
      return pmsText("Urgent");
    default:
      return priority;
  }
}

export function priorityTone(priority: string): "error" | "warning" | "info" | "secondary" {
  switch (priority) {
    case "Urgent":
      return "error";
    case "High":
      return "warning";
    case "Normal":
      return "info";
    default:
      return "secondary";
  }
}

export function categoryLabel(category: string): string {
  switch (category) {
    case "Bug":
      return pmsText("Bug");
    case "Improve":
      return pmsText("Improvement");
    case "support":
      return pmsText("Support");
    default:
      return category;
  }
}

/** The next step the PMS dashboard suggests for a ticket in this status. */
export function nextAction(status: string): string | null {
  switch (status) {
    case "Open":
      return pmsText("Verify and assign a handler");
    case "Wait For Verifying":
      return pmsText("Reproduce, record the cause");
    case "Assigned":
      return pmsText("Start, set the due date");
    case "Reopen":
      return pmsText("Read why it reopened, fix it");
    case "In Progress":
      return pmsText("Fix, update progress");
    case "Follow Up":
      return pmsText("Check the result with the customer");
    case "Wait For Response":
      return pmsText("Remind the customer");
    case "Pending":
      return pmsText("See why it is on hold");
    case "Testing":
      return pmsText("Test the fix");
    case "Pending Golive":
      return pmsText("Schedule the golive");
    case "Wait Close":
      return pmsText("Wait for the customer to confirm");
    default:
      return null;
  }
}

export type QuadrantStyle = {
  icon: typeof Zap;
  title: string;
  hint: string;
  tone: string;
};

export function quadrantStyle(key: string): QuadrantStyle {
  switch (key) {
    case "do_now":
      return {
        icon: Zap,
        title: pmsText("Do now"),
        hint: pmsText("Urgent and important"),
        tone: "text-destructive",
      };
    case "plan":
      return {
        icon: CalendarCheck,
        title: pmsText("Plan"),
        hint: pmsText("Important, not urgent"),
        tone: "text-warning",
      };
    case "delegate":
      return {
        icon: Users,
        title: pmsText("Delegate"),
        hint: pmsText("Urgent, not important"),
        tone: "text-info",
      };
    default:
      return {
        icon: Ban,
        title: pmsText("Limit"),
        hint: pmsText("Neither urgent nor important"),
        tone: "text-muted-foreground",
      };
  }
}

export function ticketUrl(baseUrl: string, id: string): string {
  return `${baseUrl}/index.php?module=HelpDesk&view=Detail&record=${encodeURIComponent(id)}`;
}

export function toItem(row: PmsQueueRow, baseUrl: string): PmsItem {
  return {
    kind: "ticket",
    id: row.id,
    number: row.number,
    title: row.title,
    status: row.status,
    priority: row.priority,
    projectId: null,
    projectLabel: row.project || null,
    hours: 0,
    url: ticketUrl(baseUrl, row.id),
  };
}

export function DueText({ row, className }: { row: PmsQueueRow; className?: string }) {
  if (row.late) {
    return (
      <span className={cn("font-medium text-destructive-foreground", className)} title={row.due}>
        {pmsText("{{days}}d late", { days: row.lateDays })}
      </span>
    );
  }
  if (!row.due) {
    return <span className={cn("text-muted-foreground", className)}>{pmsText("No due date")}</span>;
  }
  return (
    <span className={cn(row.soon ? "text-warning-foreground" : "text-foreground", className)}>
      {row.due}
    </span>
  );
}

/** SLA working minutes as PMS writes them: 3g20, 45p. */
export function slaDurationText(minutes: number): string {
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return hours
    ? `${hours}${pmsText("h")}${rest ? String(rest).padStart(2, "0") : ""}`
    : `${rest}${pmsText("m")}`;
}

/** SLA time left or past with a used-share bar; nothing without an SLA category. */
export function SlaTag({ row, className }: { row: PmsQueueRow; className?: string }) {
  if (row.slaTotal <= 0) {
    return null;
  }
  const used = Math.round(((row.slaTotal - row.slaLeft) / row.slaTotal) * 100);
  const tone = row.slaOver
    ? "text-destructive-foreground"
    : row.slaSoon
      ? "text-warning-foreground"
      : "text-muted-foreground";
  const fill = row.slaOver ? "bg-destructive" : row.slaSoon ? "bg-warning" : "bg-primary";
  const duration = slaDurationText(Math.abs(row.slaLeft));
  return (
    <span
      className={cn("inline-flex items-center gap-1 tabular-nums", tone, className)}
      title={pmsText("Used {{pct}}% of {{total}} SLA time", {
        pct: used,
        total: slaDurationText(row.slaTotal),
      })}
    >
      <b className="font-semibold">SLA</b>
      <span>
        {row.slaLeft < 0
          ? pmsText("{{duration}} over", { duration })
          : pmsText("{{duration}} left", { duration })}
      </span>
      <span className="h-1 w-8 overflow-hidden rounded-full bg-muted">
        <span
          className={cn("block h-full", fill)}
          style={{ width: `${Math.min(Math.max(used, 0), 100)}%` }}
        />
      </span>
    </span>
  );
}

export function IdleText({ row, className }: { row: PmsQueueRow; className?: string }) {
  return (
    <span
      className={cn(
        "tabular-nums",
        row.stale ? "text-destructive-foreground" : "text-muted-foreground",
        className,
      )}
      title={pmsText("Days since the last update")}
    >
      {pmsText("{{days}}d", { days: row.ageDays })}
    </span>
  );
}

export function ImportanceChip({ row }: { row: PmsQueueRow }) {
  return (
    <Badge variant="outline" className={cn(!row.important && "text-muted-foreground")}>
      {row.important ? pmsText("Important") : pmsText("Not important")}
    </Badge>
  );
}

export function OpenInPms({ row, baseUrl }: { row: PmsQueueRow; baseUrl: string }) {
  const label = pmsText("Open in PMS");
  return (
    <SharedTooltipTrigger
      label={label}
      side="bottom"
      render={
        <Button
          variant="ghost-muted"
          size="icon-xs"
          className="opacity-0 group-hover/row:opacity-100 focus-visible:opacity-100"
          aria-label={label}
          onClick={(event) => {
            event.stopPropagation();
            openUrl(ticketUrl(baseUrl, row.id));
          }}
        />
      }
    >
      <ExternalLink />
    </SharedTooltipTrigger>
  );
}

/** The ticket's title over its number, project, type and people. */
export function RowHeading({ row }: { row: PmsQueueRow }) {
  const people = [...new Set([row.receptionName, row.processingName].filter(Boolean))].join(" → ");
  return (
    <div className="min-w-0">
      <h3 className="line-clamp-2 text-sm font-medium text-foreground">{row.title}</h3>
      <p className="mt-0.5 truncate text-xs text-muted-foreground">
        {[row.number, row.project, row.category && categoryLabel(row.category), people]
          .filter(Boolean)
          .join(" · ")}
      </p>
      {row.missing.length > 0 ? (
        <p className="mt-0.5 text-xs text-destructive-foreground">
          {pmsText("Missing: {{fields}}", { fields: row.missing.join(", ") })}
        </p>
      ) : null}
    </div>
  );
}
