import { useState } from "react";
import { cn } from "~/lib/utils";
import { pmsText } from "./pms-text";
import { storedChoice } from "./pms-store";
import {
  LegendKey,
  ReportEmpty,
  ReportHint,
  ReportSection,
  ReportTabs,
} from "./pms-dashboard-report-parts";
import {
  keptIn,
  lateIn,
  RateBar,
  SLA_BAR_COLORS,
  SlaCount,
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
      return pmsText("Bug");
    case "support":
      return pmsText("Support");
    case "request":
      return pmsText("Change request");
    case "other":
      return pmsText("Other");
    case "all":
      return pmsText("All");
  }
}

const HEAD =
  "border-b border-border text-xs text-muted-foreground [&>th]:px-2 [&>th]:py-2 [&>th]:font-normal";
const ROW = "border-b border-border/50 transition-colors hover:bg-accent/50 [&>td]:p-2";

/** Per step of the SLA tickets: kept, late, on-time share, median use of the target and median time past it. */
function StageTable({ data, open }: { data: PmsDashboardSla; open: SlaOpen }) {
  if (!data.summary.stepped) {
    return <ReportEmpty text={pmsText("Category has no step targets")} />;
  }
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-sm">
        <thead>
          <tr className={HEAD}>
            <th className="text-left">{pmsText("Step")}</th>
            <th className="w-20 text-center">{pmsText("Tickets")}</th>
            <th className="w-20 text-center">{pmsText("On time")}</th>
            <th className="w-20 text-center">{pmsText("Late")}</th>
            <th className="w-36 text-left">{pmsText("On-time rate")}</th>
            <th className="w-24 text-right">{pmsText("Median use")}</th>
            <th className="w-24 text-right">{pmsText("Median late")}</th>
          </tr>
        </thead>
        <tbody>
          {PMS_SLA_STEPS.map((step) => {
            const stage = data.stages[step];
            const kept = stage.total - stage.late;
            return (
              <tr key={step} className={ROW}>
                <td>
                  <LegendKey label={slaStepLabel(step)} className={SLA_BAR_COLORS[step]} />
                </td>
                <td className="text-center tabular-nums">{stage.total}</td>
                <td className="text-center">
                  <SlaCount
                    value={kept}
                    onClick={() =>
                      open({ result: "step_kept", step, group: "", key: "" }, keptIn(step), step)
                    }
                  />
                </td>
                <td className="text-center">
                  <SlaCount
                    value={stage.late}
                    className="text-destructive-foreground"
                    onClick={() =>
                      open({ result: "", step, group: "", key: "" }, lateIn(step), step)
                    }
                  />
                </td>
                <td>
                  <RateBar rate={stage.total ? Math.round((kept / stage.total) * 100) : 0} />
                </td>
                <td
                  className={cn(
                    "text-right tabular-nums",
                    stage.usePercent !== null &&
                      stage.usePercent > 100 &&
                      "text-destructive-foreground",
                  )}
                >
                  {stage.usePercent === null ? "-" : `${stage.usePercent.toLocaleString("vi-VN")}%`}
                </td>
                <td className="text-right tabular-nums">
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
    return <ReportEmpty />;
  }
  const days = all.within.map((entry) => entry.days);
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-sm">
        <thead>
          <tr className={HEAD}>
            <th className="text-left">{pmsText("Ticket type")}</th>
            <th className="w-20 text-center">{pmsText("Completed")}</th>
            <th className="w-20 text-right">{pmsText("Median")}</th>
            {days.map((count) => (
              <th key={count} className="w-32 text-left">
                {pmsText("Within {{days}} days", {
                  days: count,
                })}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {data.resolution
            .filter((row) => row.total || row.type === "all")
            .map((row) => (
              <tr key={row.type} className={cn(ROW, row.type === "all" && "font-medium")}>
                <td>{slaTypeLabel(row.type)}</td>
                <td className="text-center">
                  <SlaCount value={row.total} onClick={() => onOpen(row.type)} />
                </td>
                <td className="text-right tabular-nums">
                  {row.median === null
                    ? "–"
                    : pmsText("{{value}} days", {
                        value: row.median.toLocaleString("vi-VN"),
                      })}
                </td>
                {row.within.map((entry) => (
                  <td
                    key={entry.days}
                    title={pmsText(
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

/** Time section: per step of the SLA tickets, or processing time per type of every completed ticket. */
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
    <ReportSection
      head={
        <>
          <ReportTabs
            value={timeTab}
            options={[
              {
                value: "stage",
                label: pmsText("By step"),
              },
              {
                value: "type",
                label: pmsText("Processing time"),
              },
            ]}
            onChange={(next) => {
              localStorage.setItem(TIME_KEY, next);
              setTimeTab(next);
            }}
          />
          <ReportHint
            text={
              timeTab === "stage"
                ? pmsText(
                    "SLA tickets completed in the period with step targets. Median use: half of the tickets use no more than this share of the step target. Median late: working hours past the target of late tickets",
                  )
                : pmsText(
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
    </ReportSection>
  );
}
