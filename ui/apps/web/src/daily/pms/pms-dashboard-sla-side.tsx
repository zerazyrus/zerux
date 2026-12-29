import { cn } from "~/lib/utils";
import { pmsText } from "./pms-text";
import {
  FOCUS_RING,
  Meter,
  ReportEmpty,
  ReportHeading,
  ReportSection,
} from "./pms-dashboard-report-parts";
import { SLA_BAR_COLORS, slaStepLabel, type SlaOpen } from "./pms-dashboard-sla-parts";
import { PMS_SLA_STEPS, type PmsDashboardSla, type PmsSlaStep } from "./pms-dashboard-sla-types";

/** One labelled bar per entry against the largest; the whole row lists its tickets. */
function BarRow({
  label,
  count,
  max,
  color,
  onClick,
}: {
  label: string;
  count: number;
  max: number;
  color: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      disabled={count === 0}
      onClick={onClick}
      className={cn(
        "grid h-7 w-full grid-cols-[minmax(0,9rem)_1fr_2.5rem] items-center gap-3 rounded-md px-2 text-left text-sm transition-colors enabled:cursor-pointer enabled:hover:bg-accent",
        FOCUS_RING,
      )}
    >
      <span className="truncate" title={label}>
        {label}
      </span>
      <Meter percent={(count / max) * 100} color={color} />
      <span className={cn("text-right tabular-nums", count === 0 && "text-muted-foreground")}>
        {count}
      </span>
    </button>
  );
}

/** Over-SLA tickets per late step and per reason of the picked period. */
export function SlaOverPanels({ data, open }: { data: PmsDashboardSla; open: SlaOpen }) {
  const overTitle = pmsText("Over SLA");
  const { late, none } = data.overSteps;
  const stepKeys: (PmsSlaStep | "")[] = none ? [...PMS_SLA_STEPS, ""] : [...PMS_SLA_STEPS];
  const stepMax = Math.max(1, none, ...PMS_SLA_STEPS.map((step) => late[step]));
  const reasonMax = Math.max(1, ...data.reasons.map((reason) => reason.count));
  const noOver = pmsText("No ticket over SLA in the period");
  return (
    <div className="flex min-w-0 flex-col gap-6">
      <ReportSection head={<ReportHeading>{pmsText("Over SLA by step")}</ReportHeading>}>
        {data.summary.overStepped ? (
          <div className="-mx-2">
            {stepKeys.map((key) => {
              const label = key ? slaStepLabel(key) : pmsText("No step late");
              return (
                <BarRow
                  key={key || "none"}
                  label={label}
                  count={key ? late[key] : none}
                  max={stepMax}
                  color={key ? SLA_BAR_COLORS[key] : "bg-muted-foreground/40"}
                  onClick={() =>
                    open(
                      {
                        result: "over",
                        step: "",
                        overSteps: key,
                        group: "",
                        key: "",
                      },
                      `${overTitle}, ${label}`,
                    )
                  }
                />
              );
            })}
            <p className="px-2 pt-1.5 text-xs text-muted-foreground">
              {pmsText(
                "{{count}} tickets over SLA. A ticket late in several steps counts in each.",
                { count: data.summary.overStepped },
              )}
            </p>
          </div>
        ) : (
          <ReportEmpty text={noOver} />
        )}
      </ReportSection>
      <ReportSection head={<ReportHeading>{pmsText("Over-SLA reasons")}</ReportHeading>}>
        {data.reasons.length ? (
          <div className="-mx-2">
            {data.reasons.map((reason) => (
              <BarRow
                key={reason.key || "none"}
                label={reason.label}
                count={reason.count}
                max={reasonMax}
                color={SLA_BAR_COLORS.over}
                onClick={() =>
                  open(
                    {
                      result: "",
                      step: "",
                      group: "reason",
                      key: reason.key,
                    },
                    `${overTitle}, ${reason.label}`,
                  )
                }
              />
            ))}
          </div>
        ) : (
          <ReportEmpty text={noOver} />
        )}
      </ReportSection>
    </div>
  );
}
