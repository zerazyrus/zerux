import { useMemo, useState, Fragment } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import { InlineButton } from "~/components/ui/button";
import { cn } from "~/lib/utils";
import { pmsText } from "./pms-text";
import { FOCUS_RING, ReportEmpty } from "./pms-dashboard-report-parts";
import { Pager } from "./pms-queue-sections";
import {
  KPI_TONE_TEXT,
  KpiAvatar,
  kpiColumnHint,
  kpiColumnLabel,
  kpiHoursLabel,
  kpiMoney,
  kpiPersonName,
  kpiRoleLabel,
  kpiTurnsText,
  type KpiDrillPick,
  type KpiOpen,
  type KpiTone,
} from "./pms-dashboard-kpi-parts";
import {
  PMS_KPI_ROLES,
  type PmsDashboardKpi,
  type PmsDashboardKpiRow,
  type PmsKpiCounts,
  type PmsKpiHours,
} from "./pms-dashboard-kpi-types";

const PAGE_SIZE = 20;
const HOURS: PmsKpiHours[] = ["in", "out"];
const TURN_COLUMNS: { key: keyof PmsKpiCounts; tone: KpiTone; pick: KpiDrillPick }[] = [
  { key: "totalTurns", tone: "neutral", pick: {} },
  { key: "excludedTurns", tone: "danger", pick: { result: "excluded" } },
  { key: "thresholdTurns", tone: "neutral", pick: { result: "threshold" } },
  { key: "paidTurns", tone: "primary", pick: { result: "paid" } },
];
const HEAT: Record<KpiTone, string[]> = {
  primary: ["bg-info/10", "bg-info/20", "bg-info/35", "bg-info/55"],
  neutral: [
    "bg-muted-foreground/8",
    "bg-muted-foreground/15",
    "bg-muted-foreground/25",
    "bg-muted-foreground/35",
  ],
  danger: ["bg-destructive/10", "bg-destructive/10", "bg-destructive/10", "bg-destructive/10"],
  amount: [],
};
const SPLIT = "border-l border-border/50";

type Group = {
  key: string;
  label: string;
  turns: number;
  amount: number;
  rows: PmsDashboardKpiRow[];
};

/** Departments with most KPI turns first, people without one last; rows keep their order inside. */
function groupByDepartment(rows: PmsDashboardKpiRow[]): Group[] {
  const groups = new Map<string, Group>();
  for (const row of rows) {
    const group = groups.get(row.department) ?? {
      key: row.department,
      label: row.departmentLabel || pmsText("No department"),
      turns: 0,
      amount: 0,
      rows: [],
    };
    group.turns += row.paidTurns;
    group.amount += row.kpiAmount ?? 0;
    group.rows.push(row);
    groups.set(row.department, group);
  }
  return [...groups.values()].sort(
    (a, b) =>
      Number(a.key === "") - Number(b.key === "") ||
      b.turns - a.turns ||
      a.label.localeCompare(b.label),
  );
}

/** A count shaded 1-4 against the largest of its column; a non-zero one with `onClick` opens its turns. */
function HeatCell({
  value,
  max,
  tone,
  title,
  onClick,
  split,
}: {
  value: number;
  max: number;
  tone: KpiTone;
  title: string;
  onClick?: (() => void) | undefined;
  split?: boolean;
}) {
  const level = value ? Math.min(4, Math.ceil((value / max) * 4)) : 0;
  return (
    <td className={cn("p-0.5", split && SPLIT)}>
      <button
        type="button"
        disabled={!value || !onClick}
        onClick={onClick}
        title={title}
        className={cn(
          "w-full rounded-md px-2 py-1 text-center tabular-nums underline-offset-2 enabled:cursor-pointer enabled:hover:underline",
          FOCUS_RING,
          level ? [HEAT[tone][level - 1], KPI_TONE_TEXT[tone]] : "text-muted-foreground/50",
        )}
      >
        {value}
      </button>
    </td>
  );
}

/** Paid ticket turns per person, grouped by department: counts, turns per role in and out of hours, then the bonus for KPI viewers. */
export function KpiTable({ data, open }: { data: PmsDashboardKpi; open: KpiOpen }) {
  const [page, setPage] = useState(1);
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  const groups = useMemo(() => groupByDepartment(data.rows), [data.rows]);
  const avatars = useMemo(
    () => new Map(data.ranking.map((row) => [row.userId, row.avatar])),
    [data.ranking],
  );
  const max = useMemo(() => {
    const largest = (value: (row: PmsDashboardKpiRow) => number): number =>
      Math.max(1, ...data.rows.map(value));
    return {
      ticketCount: largest((row) => row.ticketCount),
      ...Object.fromEntries(TURN_COLUMNS.map(({ key }) => [key, largest((row) => row[key])])),
      ...Object.fromEntries(
        HOURS.flatMap((hours) =>
          PMS_KPI_ROLES.map((role) => [
            `${hours}_${role}`,
            largest((row) => row.paid[hours][role]),
          ]),
        ),
      ),
    } as Record<string, number>;
  }, [data.rows]);
  const ordered = groups.flatMap((group) => group.rows.map((row) => ({ group, row })));
  const pageCount = Math.max(1, Math.ceil(ordered.length / PAGE_SIZE));
  const current = Math.min(page, pageCount);
  const items = ordered.slice((current - 1) * PAGE_SIZE, current * PAGE_SIZE);
  const columnCount =
    2 + TURN_COLUMNS.length + PMS_KPI_ROLES.length * 2 + (data.canSeeAmounts ? 1 : 0);
  const head = "px-2 pt-2 font-normal";
  const tallHead = "border-b border-b-border pb-2 align-bottom";

  const toggle = (key: string): void =>
    setCollapsed((previous) => {
      const next = new Set(previous);
      if (!next.delete(key)) {
        next.add(key);
      }
      return next;
    });

  return (
    <div className="flex flex-col gap-3">
      <div className="overflow-x-auto">
        <table className="w-full text-sm">
          <thead className="text-xs text-muted-foreground">
            <tr>
              <th className={cn(head, tallHead, "text-left")} rowSpan={2}>
                {pmsText("Employee")}
              </th>
              <th className={cn(head, SPLIT, tallHead)} rowSpan={2}>
                {kpiColumnLabel("ticketCount")}
              </th>
              <th className={cn(head, SPLIT)} colSpan={TURN_COLUMNS.length}>
                {pmsText("Turns")}
              </th>
              {HOURS.map((hours) => (
                <th key={hours} className={cn(head, SPLIT)} colSpan={PMS_KPI_ROLES.length}>
                  {hours === "in"
                    ? pmsText("KPI turns in hours")
                    : pmsText("KPI turns out of hours")}
                </th>
              ))}
              {data.canSeeAmounts ? (
                <th className={cn(head, SPLIT, tallHead, "text-right")} rowSpan={2}>
                  {kpiColumnLabel("kpiAmount")}
                </th>
              ) : null}
            </tr>
            <tr className="border-b border-border [&>th]:p-2 [&>th]:font-normal">
              {TURN_COLUMNS.map(({ key }, i) => (
                <th key={key} className={cn(i === 0 && SPLIT)} title={kpiColumnHint(key)}>
                  {kpiColumnLabel(key)}
                </th>
              ))}
              {HOURS.flatMap((hours) =>
                PMS_KPI_ROLES.map((role, i) => (
                  <th key={`${hours}_${role}`} className={cn(i === 0 && SPLIT)}>
                    {kpiRoleLabel(role)}
                  </th>
                )),
              )}
            </tr>
          </thead>
          <tbody>
            {items.map(({ group, row }, i) => {
              const name = kpiPersonName(row);
              const person = { user: row.userId };
              const label = (column: string): string => `${name}, ${column}`;
              return (
                <Fragment key={row.userId}>
                  {/* A group continued from the previous page repeats its header. */}
                  {i === 0 || items[i - 1]?.group !== group ? (
                    <tr className="border-b border-border/50">
                      <td colSpan={columnCount} className="pt-3 pb-1">
                        <button
                          type="button"
                          onClick={() => toggle(group.key)}
                          className={cn(
                            "flex h-7 w-full cursor-pointer items-center gap-2 rounded-md px-2 text-left transition-colors hover:bg-accent",
                            FOCUS_RING,
                          )}
                        >
                          {collapsed.has(group.key) ? (
                            <ChevronRight className="size-3.5 text-muted-foreground" />
                          ) : (
                            <ChevronDown className="size-3.5 text-muted-foreground" />
                          )}
                          <span
                            className={cn("font-medium", !group.key && "text-muted-foreground")}
                          >
                            {group.label}
                          </span>
                          <span className="text-xs text-muted-foreground tabular-nums">
                            {pmsText("{{count}} people", {
                              count: group.rows.length,
                            })}
                            {" · "}
                            {kpiTurnsText(group.turns)}
                            {data.canSeeAmounts ? ` · ${kpiMoney(group.amount)}` : ""}
                          </span>
                        </button>
                      </td>
                    </tr>
                  ) : null}
                  {collapsed.has(group.key) ? null : (
                    <tr className="border-b border-border/50 transition-colors hover:bg-accent/50">
                      <td className="px-2 py-1.5">
                        <span className="flex min-w-44 items-center gap-2">
                          <KpiAvatar name={name} url={avatars.get(row.userId) ?? ""} />
                          <span className="flex min-w-0 flex-col">
                            <button
                              type="button"
                              disabled={!row.totalTurns}
                              onClick={() => open(name, person)}
                              className={cn(
                                "truncate rounded-sm text-left underline-offset-2 enabled:cursor-pointer enabled:hover:underline",
                                FOCUS_RING,
                              )}
                            >
                              {name}
                            </button>
                            <span className="truncate text-xs text-muted-foreground">
                              {row.departmentLabel}
                            </span>
                          </span>
                        </span>
                      </td>
                      <HeatCell
                        value={row.ticketCount}
                        max={max.ticketCount ?? 0}
                        tone="neutral"
                        split
                        title={label(kpiColumnLabel("ticketCount"))}
                      />
                      {TURN_COLUMNS.map(({ key, tone, pick }, column) => (
                        <HeatCell
                          key={key}
                          value={row[key]}
                          max={max[key] ?? 0}
                          tone={tone}
                          split={column === 0}
                          title={label(kpiColumnLabel(key))}
                          onClick={() => open(label(kpiColumnLabel(key)), { ...person, ...pick })}
                        />
                      ))}
                      {HOURS.flatMap((hours) =>
                        PMS_KPI_ROLES.map((role, column) => {
                          const title = `${label(kpiHoursLabel(hours))} - ${kpiRoleLabel(role)}`;
                          return (
                            <HeatCell
                              key={`${hours}_${role}`}
                              value={row.paid[hours][role]}
                              max={max[`${hours}_${role}`] ?? 0}
                              tone="primary"
                              split={column === 0}
                              title={title}
                              onClick={() =>
                                open(title, { ...person, role, hours, result: "paid" })
                              }
                            />
                          );
                        }),
                      )}
                      {data.canSeeAmounts ? (
                        <td className={cn("px-2 py-1.5 text-right tabular-nums", SPLIT)}>
                          <InlineButton
                            disabled={!row.paidTurns}
                            onClick={() =>
                              open(label(kpiColumnLabel("kpiAmount")), {
                                ...person,
                                result: "paid",
                              })
                            }
                            className={cn(
                              "font-normal",
                              row.kpiAmount ? "text-success-foreground" : "text-muted-foreground",
                            )}
                          >
                            {kpiMoney(row.kpiAmount)}
                          </InlineButton>
                        </td>
                      ) : null}
                    </tr>
                  )}
                </Fragment>
              );
            })}
          </tbody>
        </table>
        {items.length === 0 ? <ReportEmpty /> : null}
      </div>
      {pageCount > 1 ? (
        <div className="flex justify-end">
          <Pager page={current} pageCount={pageCount} onPage={setPage} />
        </div>
      ) : null}
    </div>
  );
}
