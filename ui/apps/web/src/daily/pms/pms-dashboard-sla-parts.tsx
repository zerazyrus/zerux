import { type ReactNode } from "react";
import { Info } from "lucide-react";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import type { PmsDashboardSlaDrillQuery, PmsSlaStep } from "./pms-dashboard-sla-types";

/** One count of the SLA view to list; `step` swaps the drill columns for that step's use and lateness. */
export type SlaDrillRequest = {
  query: PmsDashboardSlaDrillQuery;
  title: string;
  step?: PmsSlaStep | undefined;
};

/** An SLA drill of the picked period; the view adds the period and its label to the title. */
export type SlaQuery = Omit<
  Extract<PmsDashboardSlaDrillQuery, { source: "sla" }>,
  "source" | "bucket"
>;
export type SlaOpen = (query: SlaQuery, label: string, step?: PmsSlaStep) => void;

export const SLA_BAR_COLORS: Record<PmsSlaStep | "met" | "over", string> = {
  reception: "bg-chart-2",
  verification: "bg-callout-important",
  processing: "bg-status-warning",
  met: "bg-callout-note",
  over: "bg-destructive",
};

export function slaStepLabel(step: PmsSlaStep): string {
  switch (step) {
    case "reception":
      return translate("dashboard.sla.stepReception", "Reception");
    case "verification":
      return translate("dashboard.sla.stepVerification", "Verification");
    case "processing":
      return translate("dashboard.sla.stepProcessing", "Processing");
  }
}

export function lateIn(step: PmsSlaStep): string {
  return translate("dashboard.sla.lateIn", "Late in {{step}}", {
    step: slaStepLabel(step),
  });
}

export function keptIn(step: PmsSlaStep): string {
  return translate("dashboard.sla.keptIn", "On time in {{step}}", {
    step: slaStepLabel(step),
  });
}

/** Working minutes as hours with one decimal, as PMS writes them. */
export function slaHours(minutes: number): string {
  return translate("dashboard.sla.hours", "{{value}} h", {
    value: (Math.round(minutes / 6) / 10).toLocaleString("vi-VN"),
  });
}

export function slaRate(total: number, over: number): number {
  return total ? Math.round(((total - over) / total) * 100) : 0;
}

// PMS colours a kept share blue from 90%, orange from 70%, red below.
function toneOf(rate: number): { fill: string; text: string } {
  return rate >= 90
    ? { fill: "bg-callout-note", text: "text-callout-note" }
    : rate >= 70
      ? { fill: "bg-status-warning", text: "text-status-warning-text" }
      : { fill: "bg-destructive", text: "text-destructive" };
}

/** A share as a short track and its percent; `toned` colours it by how much was kept. */
export function RateBar({ rate, toned = true }: { rate: number; toned?: boolean }) {
  const tone = toned ? toneOf(rate) : { fill: "bg-callout-note", text: "" };
  return (
    <div className="flex items-center gap-2">
      <div className="h-1.5 min-w-10 flex-1 rounded-full bg-muted/60">
        <div className={cn("h-1.5 rounded-full", tone.fill)} style={{ width: `${rate}%` }} />
      </div>
      <span className={cn("w-9 text-right tabular-nums", tone.text)}>{rate}%</span>
    </div>
  );
}

export type HeatTone = "neutral" | "primary" | "late";

const HEAT_TOKENS: Record<HeatTone, string> = {
  neutral: "--muted-foreground",
  primary: "--callout-note",
  late: "--destructive",
};
const HEAT_SHARES = [0, 8, 16, 26, 38];

/** A count that lists its tickets; zero stays plain. `heat` shades it 1-4 against the column's largest value. */
export function SlaCount({
  value,
  onClick,
  className,
  heat,
}: {
  value: number;
  onClick: () => void;
  className?: string | undefined;
  heat?: { max: number; tone: HeatTone };
}) {
  const level = heat && value ? Math.min(4, Math.ceil((value / heat.max) * 4)) : 0;
  const style =
    heat && level
      ? {
          backgroundColor: `color-mix(in srgb, var(${HEAT_TOKENS[heat.tone]}) ${HEAT_SHARES[level]}%, transparent)`,
        }
      : undefined;
  return value === 0 ? (
    <span className="inline-block min-w-8 rounded px-1.5 py-0.5 text-muted-foreground/50">0</span>
  ) : (
    <button
      type="button"
      onClick={onClick}
      style={style}
      className={cn(
        "inline-block min-w-8 rounded px-1.5 py-0.5 tabular-nums underline-offset-2 hover:underline",
        className,
      )}
    >
      {value}
    </button>
  );
}

/** Rounded hairline panel with a header row, the frame of every block of the SLA view. */
export function SlaPanel({
  head,
  children,
  className,
}: {
  head: ReactNode;
  children: ReactNode;
  className?: string | undefined;
}) {
  return (
    <section className={cn("min-w-0 rounded-lg border border-border/50", className)}>
      <div className="flex min-h-9 flex-wrap items-center gap-3 border-b border-border/50 px-3 py-1.5 text-xs">
        {head}
      </div>
      {children}
    </section>
  );
}

/** Text tabs of a panel header, as the report's breakdown tabs. */
export function SlaTabs<T extends string>({
  value,
  options,
  onChange,
}: {
  value: T;
  options: { value: T; label: string }[];
  onChange: (value: T) => void;
}) {
  return (
    <div className="flex flex-wrap items-center gap-3">
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          aria-pressed={option.value === value}
          onClick={() => onChange(option.value)}
          className={cn(
            "transition",
            option.value === value
              ? "font-medium text-foreground underline underline-offset-4"
              : "text-muted-foreground hover:text-foreground",
          )}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}

export function SlaHint({ text }: { text: string }) {
  return (
    <span title={text} aria-label={text} className="text-muted-foreground">
      <Info className="size-3.5" />
    </span>
  );
}

export function SlaEmpty({ text }: { text?: string }) {
  return (
    <p className="px-4 py-6 text-center text-xs text-muted-foreground">
      {text ?? translate("empty", "Nothing here.")}
    </p>
  );
}
