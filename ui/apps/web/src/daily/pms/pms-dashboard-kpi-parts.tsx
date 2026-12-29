import { useState } from "react";
import { User } from "lucide-react";
import { cn } from "~/lib/utils";
import { pmsText } from "./pms-text";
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
  primary: "text-info-foreground",
  neutral: "",
  danger: "text-destructive-foreground",
  amount: "text-success-foreground",
};

export function kpiColumnLabel(key: KpiColumn): string {
  switch (key) {
    case "ticketCount":
      return pmsText("Tickets");
    case "totalTurns":
      return pmsText("Total turns");
    case "excludedTurns":
      return pmsText("Excluded");
    case "thresholdTurns":
      return pmsText("Quota");
    case "paidTurns":
      return pmsText("KPI");
    case "kpiAmount":
      return pmsText("KPI bonus");
  }
}

export function kpiColumnHint(key: KpiColumn): string | undefined {
  switch (key) {
    case "totalTurns":
      return pmsText(
        "Each role of this person on one ticket is one turn. Total = Excluded + Quota + KPI",
      );
    case "excludedTurns":
      return pmsText(
        "Category not counted, error caused by the employee, reception without a description file, or a lower role when only one role is paid",
      );
    case "thresholdTurns":
      return pmsText("Turns within the monthly base quota, not counted for KPI");
    case "paidTurns":
      return pmsText(
        "Valid turns above the quota that earn the KPI bonus; split by role in and out of hours on the right",
      );
    default:
      return undefined;
  }
}

export function kpiRoleLabel(role: PmsKpiRole): string {
  switch (role) {
    case "reception":
      return pmsText("Reception");
    case "verification":
      return pmsText("Verification");
    case "processing":
      return pmsText("Processing");
  }
}

export function kpiHoursLabel(hours: PmsKpiHours): string {
  return hours === "in" ? pmsText("In hours") : pmsText("Out of hours");
}

export function kpiTurnsText(count: number): string {
  return pmsText("{{count}} turns", { count });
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
