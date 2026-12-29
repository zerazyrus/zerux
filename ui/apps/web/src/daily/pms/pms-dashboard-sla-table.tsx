import { useState, Fragment } from "react";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import { pmsProjectLabel } from "./pms-queue-row-parts";
import { Pager } from "./pms-queue-sections";
import { storedChoice } from "./pms-store";
import { SlaOverPanels } from "./pms-dashboard-sla-side";
import {
  keptIn,
  lateIn,
  RateBar,
  SlaCount,
  SlaEmpty,
  SlaPanel,
  SlaTabs,
  slaRate,
  slaStepLabel,
  type HeatTone,
  type SlaOpen,
  type SlaQuery,
} from "./pms-dashboard-sla-parts";
import {
  PMS_SLA_GROUPS,
  PMS_SLA_STEPS,
  type PmsDashboardSla,
  type PmsDashboardSlaRow,
  type PmsSlaGroup,
  type PmsSlaStep,
} from "./pms-dashboard-sla-types";

const GROUP_KEY = "zerux:pms:slaGroup";
const PAGE_SIZE = 10;

export function slaGroupLabel(group: PmsSlaGroup): string {
  switch (group) {
    case "sla_category":
      return translate("dashboard.sla.byCategory", "SLA category");
    case "project":
      return translate("dashboard.byProject", "Project");
    case "reception":
      return translate("dashboard.sla.byReception", "Reception user");
    case "verification":
      return translate("dashboard.sla.byVerification", "Verification user");
    case "processing":
      return translate("dashboard.sla.byProcessing", "Processing user");
  }
}

function rowName(group: PmsSlaGroup, row: PmsDashboardSlaRow): string {
  if (group === "project") {
    return pmsProjectLabel(row.key);
  }
  if (row.label) {
    return row.label;
  }
  switch (group) {
    case "reception":
      return translate("dashboard.sla.noReception", "No reception user");
    case "verification":
      return translate("dashboard.sla.noVerification", "No verification user");
    case "processing":
      return translate("dashboard.sla.noProcessing", "No processing user");
    case "sla_category":
      return row.key;
  }
}

/** The SLA table per category, project or step holder; a person tab is judged on its own step only. */
function BreakdownTable({
  group,
  rows,
  open,
}: {
  group: PmsSlaGroup;
  rows: PmsDashboardSlaRow[];
  open: SlaOpen;
}) {
  const [page, setPage] = useState(1);
  const person = group === "reception" || group === "verification" || group === "processing";
  const pageCount = Math.ceil(rows.length / PAGE_SIZE);
  const current = Math.min(page, Math.max(1, pageCount));
  const slice = rows.slice((current - 1) * PAGE_SIZE, current * PAGE_SIZE);
  // Heat shades each count against the largest of its column over every row of the tab.
  const top = (read: (row: PmsDashboardSlaRow) => number): number => Math.max(0, ...rows.map(read));
  const peak = {
    total: top((row) => row.total),
    met: top((row) => row.total - row.over),
    over: top((row) => row.over),
    stepped: top((row) => row.stepped),
    kept: person ? top((row) => row.stepped - row.late[group]) : 0,
    reception: top((row) => row.late.reception),
    verification: top((row) => row.late.verification),
    processing: top((row) => row.late.processing),
  };
  const overTitle = translate("dashboard.sla.over", "Over SLA");
  const numHead = "w-18 px-2 py-1.5 text-center font-normal";

  return (
    <>
      <div className="overflow-x-auto">
        <table className="w-full table-fixed text-xs">
          <thead className="text-muted-foreground">
            {person ? (
              <tr className="border-b border-border/50">
                <th className="px-3 py-2 text-left font-medium">{slaGroupLabel(group)}</th>
                <th className={numHead}>{translate("dashboard.sla.stepTickets", "Tickets")}</th>
                <th className={numHead} title={keptIn(group)}>
                  {translate("dashboard.sla.stepKept", "On time")}
                </th>
                <th className={numHead} title={lateIn(group)}>
                  {translate("dashboard.sla.stepLate", "Late")}
                </th>
                <th className="w-32 px-2 py-1.5 text-left font-normal">
                  {translate("dashboard.sla.keptRate", "On-time rate")}
                </th>
                <th
                  className={numHead}
                  title={translate(
                    "dashboard.sla.useMedianHint",
                    "Time used in the step against its target: half of the tickets use no more than this",
                  )}
                >
                  {translate("dashboard.sla.useMedian", "Median use")}
                </th>
                <th
                  className={numHead}
                  title={translate(
                    "dashboard.sla.ticketOverHint",
                    "Tickets over the whole SLA (all 3 steps), possibly due to another person's step. For reference only",
                  )}
                >
                  {overTitle}
                </th>
              </tr>
            ) : (
              <>
                <tr className="border-b border-border/50">
                  <th className="px-3 py-2 text-left font-medium" rowSpan={2}>
                    {slaGroupLabel(group)}
                  </th>
                  <th className={numHead} rowSpan={2}>
                    {translate("dashboard.sla.totalShort", "Total")}
                  </th>
                  <th className={numHead} rowSpan={2}>
                    {translate("dashboard.sla.met", "Met SLA")}
                  </th>
                  <th className={numHead} rowSpan={2}>
                    {overTitle}
                  </th>
                  <th className="w-32 px-2 py-1.5 text-left font-normal" rowSpan={2}>
                    {translate("dashboard.sla.rate", "Met rate")}
                  </th>
                  <th className="border-l border-border/50 px-2 pt-1.5 font-medium" colSpan={3}>
                    {translate("dashboard.sla.lateSteps", "Late step")}
                  </th>
                </tr>
                <tr className="border-b border-border/50">
                  {PMS_SLA_STEPS.map((step, index) => (
                    <th
                      key={step}
                      className={cn(numHead, index === 0 && "border-l border-border/50")}
                    >
                      {slaStepLabel(step)}
                    </th>
                  ))}
                </tr>
              </>
            )}
          </thead>
          <tbody className="divide-y divide-border/50">
            {slice.map((row) => {
              const name = rowName(group, row);
              const cell = (
                value: number,
                query: Pick<SlaQuery, "result" | "step">,
                label: string,
                max: number,
                tone: HeatTone,
                step?: PmsSlaStep,
                className?: string,
              ) => (
                <td className={cn("px-2 py-1.5 text-center", className)}>
                  <SlaCount
                    value={value}
                    heat={{ max, tone }}
                    onClick={() =>
                      open({ ...query, group, key: row.key }, `${name}, ${label}`, step)
                    }
                  />
                </td>
              );
              if (person) {
                const late = row.late[group];
                const kept = row.stepped - late;
                return (
                  <tr key={row.key}>
                    <td className="truncate px-3 py-1.5" title={name}>
                      {name}
                    </td>
                    {cell(
                      row.stepped,
                      { result: "stepped", step: group },
                      translate("dashboard.sla.stepTickets", "Tickets"),
                      peak.stepped,
                      "neutral",
                      group,
                    )}
                    {cell(
                      kept,
                      { result: "step_kept", step: group },
                      keptIn(group),
                      peak.kept,
                      "primary",
                      group,
                    )}
                    {cell(
                      late,
                      { result: "", step: group },
                      lateIn(group),
                      peak[group],
                      "late",
                      group,
                    )}
                    <td className="px-2 py-1.5">
                      {row.stepped ? (
                        <RateBar rate={Math.round((kept / row.stepped) * 100)} />
                      ) : (
                        <span className="text-muted-foreground">-</span>
                      )}
                    </td>
                    <td
                      className={cn(
                        "px-2 py-1.5 text-center tabular-nums",
                        row.useMedian === null
                          ? "text-muted-foreground"
                          : row.useMedian > 100 && "text-destructive",
                      )}
                    >
                      {row.useMedian === null ? "-" : `${row.useMedian.toLocaleString("vi-VN")}%`}
                    </td>
                    {cell(row.over, { result: "over", step: "" }, overTitle, peak.over, "neutral")}
                  </tr>
                );
              }
              return (
                <tr key={row.key}>
                  <td className="truncate px-3 py-1.5 font-medium" title={name}>
                    {name}
                  </td>
                  {cell(
                    row.total,
                    { result: "", step: "" },
                    translate("dashboard.sla.total", "Tickets with SLA"),
                    peak.total,
                    "neutral",
                  )}
                  {cell(
                    row.total - row.over,
                    { result: "met", step: "" },
                    translate("dashboard.sla.met", "Met SLA"),
                    peak.met,
                    "primary",
                  )}
                  {cell(row.over, { result: "over", step: "" }, overTitle, peak.over, "late")}
                  <td className="px-2 py-1.5">
                    <RateBar rate={slaRate(row.total, row.over)} />
                  </td>
                  {PMS_SLA_STEPS.map((step, index) => (
                    <Fragment key={step}>
                      {cell(
                        row.late[step],
                        { result: "", step },
                        lateIn(step),
                        peak[step],
                        "late",
                        step,
                        index === 0 ? "border-l border-border/50" : undefined,
                      )}
                    </Fragment>
                  ))}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      {rows.length === 0 ? <SlaEmpty /> : null}
      {pageCount > 1 ? (
        <div className="flex justify-end border-t border-border/50 px-3 py-1.5">
          <Pager page={current} pageCount={pageCount} onPage={setPage} />
        </div>
      ) : null}
    </>
  );
}

/** Breakdown table with its tabs, then over-SLA tickets per late step and per reason. */
export function SlaBoard({ data, open }: { data: PmsDashboardSla; open: SlaOpen }) {
  const [group, setGroup] = useState<PmsSlaGroup>(() =>
    storedChoice(GROUP_KEY, PMS_SLA_GROUPS, "sla_category"),
  );

  return (
    <div className="grid gap-4 xl:grid-cols-[minmax(0,1fr)_20rem]">
      <SlaPanel
        head={
          <SlaTabs
            value={group}
            options={PMS_SLA_GROUPS.map((value) => ({ value, label: slaGroupLabel(value) }))}
            onChange={(next) => {
              localStorage.setItem(GROUP_KEY, next);
              setGroup(next);
            }}
          />
        }
      >
        <BreakdownTable key={group} group={group} rows={data.groups[group]} open={open} />
      </SlaPanel>
      <SlaOverPanels data={data} open={open} />
    </div>
  );
}
