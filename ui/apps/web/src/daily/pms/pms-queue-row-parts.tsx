import { openUrl } from "../open-url";
import { Ban, CalendarCheck, ExternalLink, Users, Zap } from "lucide-react";
import { translate } from "./pms-i18n";
import { Button } from "../ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "../ui/overlays";
import { cn } from "~/lib/utils";
import type { PmsItem } from "./pms-types";
import { PMS_NO_PROJECT, type PmsQueueRow } from "./pms-dashboard-types";

export function pmsProjectLabel(project: string): string {
  return project === PMS_NO_PROJECT ? translate("dashboard.noProject", "No project") : project;
}

export function priorityLabel(priority: string): string {
  switch (priority) {
    case "Low":
      return translate("priority.low", "Low");
    case "Normal":
      return translate("priority.normal", "Normal");
    case "High":
      return translate("priority.high", "High");
    case "Urgent":
      return translate("priority.urgent", "Urgent");
    default:
      return priority;
  }
}

export function priorityTone(priority: string): string {
  switch (priority) {
    case "Urgent":
      return "border-destructive/40 bg-destructive/10 text-destructive";
    case "High":
      return "border-amber-500/40 bg-amber-500/10 text-amber-700 dark:text-amber-300";
    case "Normal":
      return "border-sky-500/30 bg-sky-500/10 text-sky-700 dark:text-sky-300";
    default:
      return "border-border/60 bg-muted/40 text-muted-foreground";
  }
}

export function categoryLabel(category: string): string {
  switch (category) {
    case "Bug":
      return translate("category.bug", "Bug");
    case "Improve":
      return translate("category.improve", "Improvement");
    case "support":
      return translate("category.support", "Support");
    default:
      return category;
  }
}

/** The next step the PMS dashboard suggests for a ticket in this status. */
export function nextAction(status: string): string | null {
  switch (status) {
    case "Open":
      return translate("next.open", "Verify and assign a handler");
    case "Wait For Verifying":
      return translate("next.verifying", "Reproduce, record the cause");
    case "Assigned":
      return translate("next.assigned", "Start, set the due date");
    case "Reopen":
      return translate("next.reopen", "Read why it reopened, fix it");
    case "In Progress":
      return translate("next.inProgress", "Fix, update progress");
    case "Follow Up":
      return translate("next.followUp", "Check the result with the customer");
    case "Wait For Response":
      return translate("next.waitResponse", "Remind the customer");
    case "Pending":
      return translate("next.pending", "See why it is on hold");
    case "Testing":
      return translate("next.testing", "Test the fix");
    case "Pending Golive":
      return translate("next.golive", "Schedule the golive");
    case "Wait Close":
      return translate("next.waitClose", "Wait for the customer to confirm");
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
        title: translate("quadrant.doNow.title", "Do now"),
        hint: translate("quadrant.doNow.hint", "Urgent and important"),
        tone: "border-destructive/35 bg-destructive/8 text-destructive",
      };
    case "plan":
      return {
        icon: CalendarCheck,
        title: translate("quadrant.plan.title", "Plan"),
        hint: translate("quadrant.plan.hint", "Important, not urgent"),
        tone: "border-amber-500/35 bg-amber-500/8 text-amber-700 dark:text-amber-300",
      };
    case "delegate":
      return {
        icon: Users,
        title: translate("quadrant.delegate.title", "Delegate"),
        hint: translate("quadrant.delegate.hint", "Urgent, not important"),
        tone: "border-sky-500/35 bg-sky-500/8 text-sky-700 dark:text-sky-300",
      };
    default:
      return {
        icon: Ban,
        title: translate("quadrant.limit.title", "Limit"),
        hint: translate("quadrant.limit.hint", "Neither urgent nor important"),
        tone: "border-border bg-muted/50 text-muted-foreground",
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
      <span className={cn("font-medium text-destructive", className)} title={row.due}>
        {translate("lateDays", "{{days}}d late", { days: row.lateDays })}
      </span>
    );
  }
  if (!row.due) {
    return (
      <span className={cn("text-muted-foreground", className)}>
        {translate("noDue", "No due date")}
      </span>
    );
  }
  return (
    <span
      className={cn(row.soon ? "text-amber-700 dark:text-amber-300" : "text-foreground", className)}
    >
      {row.due}
    </span>
  );
}

/** SLA working minutes as PMS writes them: 3g20, 45p. */
export function slaDurationText(minutes: number): string {
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return hours
    ? `${hours}${translate("sla.hourShort", "h")}${rest ? String(rest).padStart(2, "0") : ""}`
    : `${rest}${translate("sla.minuteShort", "m")}`;
}

/** SLA time left or past with a used-share bar; nothing without an SLA category. */
export function SlaTag({ row, className }: { row: PmsQueueRow; className?: string }) {
  if (row.slaTotal <= 0) {
    return null;
  }
  const used = Math.round(((row.slaTotal - row.slaLeft) / row.slaTotal) * 100);
  const tone = row.slaOver
    ? "text-destructive"
    : row.slaSoon
      ? "text-amber-700 dark:text-amber-300"
      : "text-muted-foreground";
  const fill = row.slaOver ? "bg-destructive" : row.slaSoon ? "bg-amber-500" : "bg-primary";
  const duration = slaDurationText(Math.abs(row.slaLeft));
  return (
    <span
      className={cn("inline-flex items-center gap-1 tabular-nums", tone, className)}
      title={translate("sla.tip", "Used {{pct}}% of {{total}} SLA time", {
        pct: used,
        total: slaDurationText(row.slaTotal),
      })}
    >
      <b className="font-semibold">SLA</b>
      <span>
        {row.slaLeft < 0
          ? translate("sla.past", "{{duration}} over", { duration })
          : translate("sla.left", "{{duration}} left", { duration })}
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
        row.stale ? "text-destructive" : "text-muted-foreground",
        className,
      )}
      title={translate("idleHint", "Days since the last update")}
    >
      {translate("days", "{{days}}d", { days: row.ageDays })}
    </span>
  );
}

export function ImportanceChip({ row }: { row: PmsQueueRow }) {
  return (
    <span
      className={cn(
        "inline-flex shrink-0 items-center rounded-md border px-1.5 py-0.5 text-2xs",
        row.important
          ? "border-foreground/30 font-medium text-foreground"
          : "border-border/60 text-muted-foreground",
      )}
    >
      {row.important
        ? translate("important", "Important")
        : translate("notImportant", "Not important")}
    </span>
  );
}

export function OpenInPms({ row, baseUrl }: { row: PmsQueueRow; baseUrl: string }) {
  const label = translate("openInPms", "Open in PMS");
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          className="text-muted-foreground opacity-0 transition group-hover/row:opacity-100 focus-visible:opacity-100"
          aria-label={label}
          onClick={(event) => {
            event.stopPropagation();
            openUrl(ticketUrl(baseUrl, row.id));
          }}
        >
          <ExternalLink className="size-3.5" />
        </Button>
      </TooltipTrigger>
      <TooltipContent side="bottom" sideOffset={6}>
        {label}
      </TooltipContent>
    </Tooltip>
  );
}

export function RowHeading({ row }: { row: PmsQueueRow }) {
  const people = [row.receptionName, row.processingName].filter(Boolean);
  const uniquePeople = [...new Set(people)];
  return (
    <div className="min-w-0">
      <div className="flex min-w-0 items-center gap-1.5 text-2xs text-muted-foreground">
        <span className="shrink-0 font-mono">{row.number}</span>
        {row.project ? (
          <>
            <span aria-hidden>·</span>
            <span className="truncate">{row.project}</span>
          </>
        ) : null}
      </div>
      <h3 className="mt-0.5 line-clamp-2 text-[13px] leading-snug font-medium text-foreground">
        {row.title}
      </h3>
      <div className="mt-1 flex min-w-0 items-center gap-1.5 text-2xs text-muted-foreground">
        {row.category ? <span className="shrink-0">{categoryLabel(row.category)}</span> : null}
        {uniquePeople.length > 0 ? (
          <>
            <span aria-hidden>·</span>
            <span className="truncate">{uniquePeople.join(" → ")}</span>
          </>
        ) : null}
      </div>
      {row.missing.length > 0 ? (
        <p className="mt-1 text-2xs text-destructive">
          {translate("missing", "Missing: {{fields}}", {
            fields: row.missing.join(", "),
          })}
        </p>
      ) : null}
    </div>
  );
}
