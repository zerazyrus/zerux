import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import {
  SLA_BAR_COLORS,
  SlaEmpty,
  SlaPanel,
  slaStepLabel,
  type SlaOpen,
} from "./pms-dashboard-sla-parts";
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
      className="grid w-full grid-cols-[minmax(0,9rem)_1fr_2.5rem] items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs enabled:hover:bg-muted/40"
    >
      <span className="truncate" title={label}>
        {label}
      </span>
      <span className="h-2 rounded-full bg-muted/60">
        <span
          className={cn("block h-2 rounded-full", color)}
          style={{ width: `${(count / max) * 100}%` }}
        />
      </span>
      <span
        className={cn(
          "text-right font-semibold tabular-nums",
          count === 0 && "text-muted-foreground",
        )}
      >
        {count}
      </span>
    </button>
  );
}

/** Over-SLA tickets per late step and per reason of the picked period. */
export function SlaOverPanels({ data, open }: { data: PmsDashboardSla; open: SlaOpen }) {
  const overTitle = translate("dashboard.sla.over", "Over SLA");
  const { late, none } = data.overSteps;
  const stepKeys: (PmsSlaStep | "")[] = none ? [...PMS_SLA_STEPS, ""] : [...PMS_SLA_STEPS];
  const stepMax = Math.max(1, none, ...PMS_SLA_STEPS.map((step) => late[step]));
  const reasonMax = Math.max(1, ...data.reasons.map((reason) => reason.count));
  const noOver = translate("dashboard.sla.noOver", "No ticket over SLA in the period");
  return (
    <div className="flex min-w-0 flex-col gap-4">
      <SlaPanel
        head={
          <span className="font-medium">
            {translate("dashboard.sla.overSteps", "Over SLA by step")}
          </span>
        }
      >
        {data.summary.overStepped ? (
          <div className="p-1.5">
            {stepKeys.map((key) => {
              const label = key
                ? slaStepLabel(key)
                : translate("dashboard.sla.noStepLate", "No step late");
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
            <p className="px-2 pt-1 pb-1.5 text-2xs text-muted-foreground">
              {translate(
                "dashboard.sla.overStepsFoot",
                "{{count}} tickets over SLA. A ticket late in several steps counts in each.",
                { count: data.summary.overStepped },
              )}
            </p>
          </div>
        ) : (
          <SlaEmpty text={noOver} />
        )}
      </SlaPanel>
      <SlaPanel
        head={
          <span className="font-medium">
            {translate("dashboard.sla.reasons", "Over-SLA reasons")}
          </span>
        }
      >
        {data.reasons.length ? (
          <div className="p-1.5">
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
          <SlaEmpty text={noOver} />
        )}
      </SlaPanel>
    </div>
  );
}
