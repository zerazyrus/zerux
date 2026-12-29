import { useState } from "react";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import { storedChoice } from "./pms-store";
import {
  keptIn,
  lateIn,
  RateBar,
  SLA_BAR_COLORS,
  SlaCount,
  SlaEmpty,
  SlaHint,
  SlaPanel,
  SlaTabs,
  slaHours,
  slaStepLabel,
  type SlaOpen,
} from "./pms-dashboard-sla-parts";
import {
  PMS_SLA_STEPS,
  type PmsDashboardSla,
  type PmsSlaResolutionType,
} from "./pms-dashboard-sla-types";

const TIME_KEY = "zerux:pms:slaTime";
const TIME_TABS = ["stage", "type"] as const;
type TimeTab = (typeof TIME_TABS)[number];

export function slaTypeLabel(type: PmsSlaResolutionType): string {
  switch (type) {
    case "bug":
      return translate("dashboard.sla.typeBug", "Bug");
    case "support":
      return translate("dashboard.sla.typeSupport", "Support");
    case "request":
      return translate("dashboard.sla.typeRequest", "Change request");
    case "other":
      return translate("dashboard.sla.typeOther", "Other");
    case "all":
      return translate("dashboard.sla.typeAll", "All");
  }
}

/** Per step of the SLA tickets: kept, late, on-time share, median use of the target and median time past it. */
function StageTable({ data, open }: { data: PmsDashboardSla; open: SlaOpen }) {
  if (!data.summary.stepped) {
    return (
      <SlaEmpty text={translate("dashboard.sla.noStepTarget", "Category has no step targets")} />
    );
  }
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-xs">
        <thead className="text-muted-foreground [&_th]:px-2 [&_th]:py-1.5 [&_th]:font-normal">
          <tr className="border-b border-border/50">
            <th className="!px-3 text-left !font-medium">
              {translate("dashboard.sla.stage", "Step")}
            </th>
            <th className="w-18 text-center">
              {translate("dashboard.sla.stepTickets", "Tickets")}
            </th>
            <th className="w-18 text-center">{translate("dashboard.sla.stepKept", "On time")}</th>
            <th className="w-18 text-center">{translate("dashboard.sla.stepLate", "Late")}</th>
            <th className="w-36 text-left">
              {translate("dashboard.sla.keptRate", "On-time rate")}
            </th>
            <th className="w-24 text-right">
              {translate("dashboard.sla.useMedian", "Median use")}
            </th>
            <th className="w-24 text-right">
              {translate("dashboard.sla.pastMedian", "Median late")}
            </th>
          </tr>
        </thead>
        <tbody className="divide-y divide-border/50">
          {PMS_SLA_STEPS.map((step) => {
            const stage = data.stages[step];
            const kept = stage.total - stage.late;
            return (
              <tr key={step}>
                <td className="px-3 py-1.5">
                  <span className="flex items-center gap-1.5">
                    <span className={cn("size-2 rounded-sm", SLA_BAR_COLORS[step])} />
                    {slaStepLabel(step)}
                  </span>
                </td>
                <td className="px-2 py-1.5 text-center tabular-nums">{stage.total}</td>
                <td className="px-2 py-1.5 text-center">
                  <SlaCount
                    value={kept}
                    onClick={() =>
                      open({ result: "step_kept", step, group: "", key: "" }, keptIn(step), step)
                    }
                  />
                </td>
                <td className="px-2 py-1.5 text-center">
                  <SlaCount
                    value={stage.late}
                    className="text-destructive"
                    onClick={() =>
                      open({ result: "", step, group: "", key: "" }, lateIn(step), step)
                    }
                  />
                </td>
                <td className="px-2 py-1.5">
                  <RateBar rate={stage.total ? Math.round((kept / stage.total) * 100) : 0} />
                </td>
                <td
                  className={cn(
                    "px-2 py-1.5 text-right tabular-nums",
                    stage.usePercent !== null && stage.usePercent > 100 && "text-destructive",
                  )}
                >
                  {stage.usePercent === null ? "-" : `${stage.usePercent.toLocaleString("vi-VN")}%`}
                </td>
                <td className="px-2 py-1.5 text-right tabular-nums">
                  {stage.pastMedian === null ? "-" : slaHours(stage.pastMedian)}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

/** Every completed ticket of the picked period per type: median working days and share done within 1, 3 and 5 days. */
function ResolutionTable({
  data,
  onOpen,
}: {
  data: PmsDashboardSla;
  onOpen: (type: PmsSlaResolutionType) => void;
}) {
  const all = data.resolution.find((row) => row.type === "all");
  if (!all?.total) {
    return <SlaEmpty />;
  }
  const days = all.within.map((entry) => entry.days);
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-xs">
        <thead className="text-muted-foreground [&_th]:px-2 [&_th]:py-1.5 [&_th]:font-normal">
          <tr className="border-b border-border/50">
            <th className="!px-3 text-left !font-medium">
              {translate("dashboard.sla.byType", "Ticket type")}
            </th>
            <th className="w-20 text-center">
              {translate("dashboard.sla.completed", "Completed")}
            </th>
            <th className="w-20 text-right">{translate("dashboard.sla.median", "Median")}</th>
            {days.map((count) => (
              <th key={count} className="w-32 text-left">
                {translate("dashboard.sla.within", "Within {{days}} days", {
                  days: count,
                })}
              </th>
            ))}
          </tr>
        </thead>
        <tbody className="divide-y divide-border/50">
          {data.resolution
            .filter((row) => row.total || row.type === "all")
            .map((row) => (
              <tr key={row.type} className={cn(row.type === "all" && "bg-muted/30")}>
                <td className="px-3 py-1.5 font-medium">{slaTypeLabel(row.type)}</td>
                <td className="px-2 py-1.5 text-center">
                  <SlaCount value={row.total} onClick={() => onOpen(row.type)} />
                </td>
                <td className="px-2 py-1.5 text-right tabular-nums">
                  {row.median === null
                    ? "–"
                    : translate("dashboard.sla.days", "{{value}} days", {
                        value: row.median.toLocaleString("vi-VN"),
                      })}
                </td>
                {row.within.map((entry) => (
                  <td
                    key={entry.days}
                    className="px-2 py-1.5"
                    title={translate(
                      "dashboard.sla.withinTip",
                      "{{count}} of {{total}} tickets done within {{days}} working days",
                      { count: entry.count, total: row.total, days: entry.days },
                    )}
                  >
                    <RateBar rate={Math.round((entry.count / row.total) * 100)} toned={false} />
                  </td>
                ))}
              </tr>
            ))}
        </tbody>
      </table>
    </div>
  );
}

/** Time panel: per step of the SLA tickets, or processing time per type of every completed ticket. */
export function SlaTimePanel({
  data,
  open,
  onOpenType,
}: {
  data: PmsDashboardSla;
  open: SlaOpen;
  onOpenType: (type: PmsSlaResolutionType) => void;
}) {
  const [timeTab, setTimeTab] = useState<TimeTab>(() => storedChoice(TIME_KEY, TIME_TABS, "stage"));
  return (
    <SlaPanel
      head={
        <>
          <SlaTabs
            value={timeTab}
            options={[
              {
                value: "stage",
                label: translate("dashboard.sla.stages", "By step"),
              },
              {
                value: "type",
                label: translate("dashboard.sla.resolution", "Processing time"),
              },
            ]}
            onChange={(next) => {
              localStorage.setItem(TIME_KEY, next);
              setTimeTab(next);
            }}
          />
          <SlaHint
            text={
              timeTab === "stage"
                ? translate(
                    "dashboard.sla.stagesHint",
                    "SLA tickets completed in the period with step targets. Median use: half of the tickets use no more than this share of the step target. Median late: working hours past the target of late tickets",
                  )
                : translate(
                    "dashboard.sla.resolutionHint",
                    "Every ticket completed in the period, with or without an SLA category. Counted in working days of the SLA calendar, from ticket creation to completion, customer waiting included.",
                  )
            }
          />
        </>
      }
    >
      {timeTab === "stage" ? (
        <StageTable data={data} open={open} />
      ) : (
        <ResolutionTable data={data} onOpen={onOpenType} />
      )}
    </SlaPanel>
  );
}
