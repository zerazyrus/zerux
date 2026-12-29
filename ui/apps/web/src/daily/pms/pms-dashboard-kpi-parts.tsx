import { useState, type ReactNode } from "react";
import { Info, User } from "lucide-react";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import type {
  PmsDashboardKpiDrillArgs,
  PmsKpiCounts,
  PmsKpiHours,
  PmsKpiRole,
} from "./pms-dashboard-kpi-types";

/** The narrowing of one clickable KPI count. */
export type KpiDrillPick = Partial<
  Pick<PmsDashboardKpiDrillArgs, "user" | "role" | "hours" | "result" | "mine">
>;
export type KpiOpen = (label: string, pick: KpiDrillPick) => void;

export type KpiColumn = keyof PmsKpiCounts | "kpiAmount";
export type KpiTone = "primary" | "neutral" | "danger" | "amount";

export const KPI_TONE_TEXT: Record<KpiTone, string> = {
  primary: "text-callout-note",
  neutral: "",
  danger: "text-destructive",
  amount: "text-status-success",
};

export function kpiColumnLabel(key: KpiColumn): string {
  switch (key) {
    case "ticketCount":
      return translate("dashboard.kpi.colTickets", "Tickets");
    case "totalTurns":
      return translate("dashboard.kpi.colTotalTurns", "Total turns");
    case "excludedTurns":
      return translate("dashboard.kpi.colExcluded", "Excluded");
    case "thresholdTurns":
      return translate("dashboard.kpi.colThreshold", "Quota");
    case "paidTurns":
      return translate("dashboard.kpi.colPaid", "KPI");
    case "kpiAmount":
      return translate("dashboard.kpi.colAmount", "KPI bonus");
  }
}

export function kpiColumnHint(key: KpiColumn): string | undefined {
  switch (key) {
    case "totalTurns":
      return translate(
        "dashboard.kpi.colTotalTurnsHint",
        "Each role of this person on one ticket is one turn. Total = Excluded + Quota + KPI",
      );
    case "excludedTurns":
      return translate(
        "dashboard.kpi.colExcludedHint",
        "Category not counted, error caused by the employee, reception without a description file, or a lower role when only one role is paid",
      );
    case "thresholdTurns":
      return translate(
        "dashboard.kpi.colThresholdHint",
        "Turns within the monthly base quota, not counted for KPI",
      );
    case "paidTurns":
      return translate(
        "dashboard.kpi.colPaidHint",
        "Valid turns above the quota that earn the KPI bonus; split by role in and out of hours on the right",
      );
    default:
      return undefined;
  }
}

export function kpiRoleLabel(role: PmsKpiRole): string {
  switch (role) {
    case "reception":
      return translate("dashboard.kpi.colReception", "Reception");
    case "verification":
      return translate("dashboard.kpi.colVerification", "Verification");
    case "processing":
      return translate("dashboard.kpi.colProcessing", "Processing");
  }
}

export function kpiHoursLabel(hours: PmsKpiHours): string {
  return hours === "in"
    ? translate("dashboard.kpi.colInHours", "In hours")
    : translate("dashboard.kpi.colOutHours", "Out of hours");
}

export function kpiTurnsText(count: number): string {
  return translate("dashboard.kpi.nTurns", "{{count}} turns", { count });
}

/** An amount hidden from the user comes as null. */
export function kpiMoney(value: number | null): string {
  return value === null ? "-" : value.toLocaleString("vi-VN");
}

/** Role holders that are no longer users show their id. */
export function kpiPersonName(person: { name: string; userId: string }): string {
  return person.name || `#${person.userId}`;
}

/** PMS avatar image, the initials of the last two words when it is missing or fails to load. */
export function KpiAvatar({
  name,
  url,
  className,
}: {
  name: string;
  url: string;
  className?: string | undefined;
}) {
  const [failedUrl, setFailedUrl] = useState("");
  const words = name.startsWith("#") ? [] : name.trim().split(/\s+/).slice(-2);
  return (
    <span
      className={cn(
        "inline-flex size-7 shrink-0 items-center justify-center overflow-hidden rounded-full bg-muted text-2xs font-medium text-muted-foreground",
        className,
      )}
    >
      {url && failedUrl !== url ? (
        <img
          src={url}
          alt=""
          loading="lazy"
          className="size-full object-cover"
          onError={() => setFailedUrl(url)}
        />
      ) : words.length > 0 ? (
        words.map((word) => word.charAt(0).toUpperCase()).join("")
      ) : (
        <User className="size-1/2" />
      )}
    </span>
  );
}

export function KpiHint({ text }: { text: string }) {
  return (
    <span title={text} className="inline-flex text-muted-foreground">
      <Info className="size-3.5" />
    </span>
  );
}

/** One count tile (KpiMetric.tpl): the value over its label; a non-zero count opens its turns. */
export function KpiMetric({
  label,
  value,
  tone,
  count,
  note,
  onClick,
}: {
  label: string;
  value: ReactNode;
  tone: KpiTone;
  /** The turns behind the tile; 0 or absent keeps it static. */
  count?: number;
  note?: string | undefined;
  onClick?: (() => void) | undefined;
}) {
  const clickable = onClick !== undefined && (count ?? 0) > 0;
  return (
    <button
      type="button"
      disabled={!clickable}
      onClick={onClick}
      title={label}
      className={cn(
        "flex min-w-0 flex-col rounded-lg border border-border/50 px-3 py-2 text-left disabled:cursor-default",
        clickable && "transition hover:bg-muted/40",
      )}
    >
      <span
        className={cn(
          "truncate text-lg font-semibold tabular-nums",
          KPI_TONE_TEXT[tone],
          count === 0 && "opacity-50",
        )}
      >
        {value}
      </span>
      <span className="truncate text-2xs text-muted-foreground">{label}</span>
      {note ? <span className="truncate text-3xs text-muted-foreground">{note}</span> : null}
    </button>
  );
}
