import { InlineButton } from "~/components/ui/button";
import { cn } from "~/lib/utils";
import { Meter } from "./pms-dashboard-report-parts";
import { pmsText } from "./pms-text";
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
  reception: "bg-info",
  verification: "bg-success",
  processing: "bg-warning",
  met: "bg-info",
  over: "bg-destructive",
};

export function slaStepLabel(step: PmsSlaStep): string {
  switch (step) {
    case "reception":
      return pmsText("Reception");
    case "verification":
      return pmsText("Verification");
    case "processing":
      return pmsText("Processing");
  }
}

export function lateIn(step: PmsSlaStep): string {
  return pmsText("Late in {{step}}", {
    step: slaStepLabel(step),
  });
}

export function keptIn(step: PmsSlaStep): string {
  return pmsText("On time in {{step}}", {
    step: slaStepLabel(step),
  });
}

/** Working minutes as hours with one decimal, as PMS writes them. */
export function slaHours(minutes: number): string {
  return pmsText("{{value}} h", {
    value: (Math.round(minutes / 6) / 10).toLocaleString("vi-VN"),
  });
}

export function slaRate(total: number, over: number): number {
  return total ? Math.round(((total - over) / total) * 100) : 0;
}

// PMS colours a kept share blue from 90%, orange from 70%, red below.
function toneOf(rate: number): { fill: string; text: string } {
  return rate >= 90
    ? { fill: "bg-info", text: "text-info-foreground" }
    : rate >= 70
      ? { fill: "bg-warning", text: "text-warning-foreground" }
      : { fill: "bg-destructive", text: "text-destructive-foreground" };
}

/** A share as a short track and its percent; `toned` colours it by how much was kept. */
export function RateBar({ rate, toned = true }: { rate: number; toned?: boolean }) {
  const tone = toned ? toneOf(rate) : { fill: "bg-info", text: "" };
  return (
    <div className="flex items-center gap-2">
      <Meter className="min-w-10 flex-1" percent={rate} color={tone.fill} />
      <span className={cn("w-9 text-right tabular-nums", tone.text)}>{rate}%</span>
    </div>
  );
}

export type HeatTone = "neutral" | "primary" | "late";

const HEAT_TOKENS: Record<HeatTone, string> = {
  neutral: "--muted-foreground",
  primary: "--info",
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
    <span className="inline-block min-w-8 px-1.5 text-center text-muted-foreground/50">0</span>
  ) : (
    <InlineButton
      onClick={onClick}
      style={style}
      className={cn(
        "min-w-8 justify-center rounded-md px-1.5 py-0.5 font-normal tabular-nums",
        className,
      )}
    >
      {value}
    </InlineButton>
  );
}
