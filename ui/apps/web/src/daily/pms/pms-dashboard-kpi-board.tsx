import { cn } from "~/lib/utils";
import { pmsText } from "./pms-text";
import {
  Meter,
  Metric,
  ReportEmpty,
  ReportHeading,
  ReportHint,
  ReportSection,
} from "./pms-dashboard-report-parts";
import {
  KPI_TONE_TEXT,
  KpiAvatar,
  kpiColumnLabel,
  kpiMoney,
  kpiPersonName,
  kpiTurnsText,
  type KpiDrillPick,
  type KpiOpen,
  type KpiTone,
} from "./pms-dashboard-kpi-parts";
import type { PmsDashboardKpi, PmsDashboardKpiRankEntry } from "./pms-dashboard-kpi-types";

// Second, first, third from the left.
const PODIUM_PLACES = [1, 0, 2];
const STEP_HEIGHT = ["h-16", "h-11", "h-8"];
const ME = "rounded-md bg-info/8";
const RANK =
  "absolute -right-1 -bottom-1 flex items-center justify-center rounded-full font-medium tabular-nums ring-2 ring-background";

function Person({ row }: { row: PmsDashboardKpiRankEntry }) {
  return (
    <span className="flex min-w-0 flex-col">
      <span className="truncate text-sm text-foreground">{kpiPersonName(row)}</span>
      <span className="truncate text-xs text-muted-foreground">{row.departmentLabel}</span>
    </span>
  );
}

/** Top three on steps sized by place; a place nobody holds keeps its step, dashed. */
function Podium({ ranking, meId }: { ranking: PmsDashboardKpiRankEntry[]; meId: string }) {
  if (ranking.length === 0) {
    return <ReportEmpty />;
  }
  return (
    <div className="flex items-end justify-center gap-2">
      {PODIUM_PLACES.map((place) => {
        const row = ranking[place];
        if (!row) {
          return (
            <div key={place} className="flex w-28 flex-col justify-end">
              <div
                className={cn(
                  "flex items-start justify-center rounded-t-md border border-b-0 border-dashed border-border pt-1 text-sm text-muted-foreground tabular-nums",
                  STEP_HEIGHT[place],
                )}
              >
                {place + 1}
              </div>
            </div>
          );
        }
        return (
          <div
            key={place}
            className={cn(
              "flex w-28 min-w-0 flex-col items-center gap-0.5 pt-1 text-center",
              row.userId === meId && ME,
            )}
          >
            <span className="relative mb-1">
              <KpiAvatar
                name={kpiPersonName(row)}
                url={row.avatar}
                className={place === 0 ? "size-14 text-sm" : "size-11 text-xs"}
              />
              <span
                className={cn(
                  RANK,
                  "size-5 text-2xs",
                  row.rank === 1
                    ? "bg-primary text-primary-foreground"
                    : "bg-secondary text-secondary-foreground",
                )}
              >
                {row.rank}
              </span>
            </span>
            <span className="flex w-full justify-center px-1">
              <Person row={row} />
            </span>
            <span className="text-xs text-info-foreground tabular-nums">
              {kpiTurnsText(row.paidTurns)}
            </span>
            <div
              className={cn(
                "mt-1 flex w-full items-start justify-center rounded-t-md pt-1 text-sm font-medium tabular-nums",
                STEP_HEIGHT[place],
                place === 0 ? "bg-primary/16" : "bg-foreground/6",
              )}
            >
              {row.rank}
            </div>
          </div>
        );
      })}
    </div>
  );
}

/** Ranks 4 - 20 flowing into two columns, each with a bar against the leader. */
function RankList({ ranking, meId }: { ranking: PmsDashboardKpiRankEntry[]; meId: string }) {
  const max = Math.max(1, ranking[0]?.paidTurns ?? 0);
  return (
    <div className="-mx-2 gap-4 sm:columns-2">
      {ranking.slice(3).map((row) => (
        <div
          key={row.userId}
          className={cn("mb-1 break-inside-avoid px-2 py-1", row.userId === meId && ME)}
        >
          <div className="flex items-center gap-2">
            <span className="relative">
              <KpiAvatar name={kpiPersonName(row)} url={row.avatar} />
              <span className={cn(RANK, "size-4 bg-secondary text-3xs text-secondary-foreground")}>
                {row.rank}
              </span>
            </span>
            <span className="min-w-0 flex-1">
              <Person row={row} />
            </span>
            <span className="shrink-0 text-xs tabular-nums">{kpiTurnsText(row.paidTurns)}</span>
          </div>
          <Meter className="mt-1.5 h-1" percent={(row.paidTurns / max) * 100} color="bg-info" />
        </div>
      ))}
    </div>
  );
}

/** The user's own counters; every non-zero count opens its own turns. */
function MineMetrics({ data, open }: { data: PmsDashboardKpi; open: KpiOpen }) {
  const { me } = data;
  const turns = (
    label: string,
    count: number,
    tone: KpiTone,
    pick: KpiDrillPick,
    value: number | string = count,
  ) => (
    <Metric
      title={label}
      value={value}
      tone={count > 0 ? KPI_TONE_TEXT[tone] : "text-muted-foreground"}
      onClick={count > 0 ? () => open(label, { mine: true, ...pick }) : undefined}
    />
  );
  return (
    <div className="grid grid-cols-2 gap-x-6 gap-y-3 sm:grid-cols-3">
      {data.paysReward
        ? turns(
            kpiColumnLabel("kpiAmount"),
            me.paidTurns,
            "amount",
            { result: "paid" },
            kpiMoney(me.kpiAmount),
          )
        : null}
      <Metric
        title={pmsText("Rank")}
        value={me.rank ? `#${me.rank}` : "-"}
        tone={KPI_TONE_TEXT.primary}
        note={
          me.behind
            ? pmsText("{{count}} turns to the next rank", {
                count: me.behind,
              })
            : undefined
        }
      />
      <Metric title={kpiColumnLabel("ticketCount")} value={me.ticketCount} />
      {turns(kpiColumnLabel("totalTurns"), me.totalTurns, "neutral", {})}
      {turns(kpiColumnLabel("excludedTurns"), me.excludedTurns, "danger", { result: "excluded" })}
      {turns(kpiColumnLabel("thresholdTurns"), me.thresholdTurns, "neutral", {
        result: "threshold",
      })}
      {turns(kpiColumnLabel("paidTurns"), me.paidTurns, "primary", { result: "paid" })}
      {turns(pmsText("KPI in hours"), me.inHoursTurns, "primary", { result: "paid", hours: "in" })}
      {turns(pmsText("KPI out of hours"), me.outHoursTurns, "primary", {
        result: "paid",
        hours: "out",
      })}
    </div>
  );
}

/** Competition top (podium + ranks 4 - 20) and the user's own counters; nobody past the podium lets the counters take the place of the rest. */
export function KpiBoard({ data, open }: { data: PmsDashboardKpi; open: KpiOpen }) {
  const hasRest = data.ranking.length > 3;
  return (
    <div
      className={cn(
        "grid gap-x-10 gap-y-6",
        hasRest ? "lg:grid-cols-3" : "lg:grid-cols-[minmax(0,1fr)_minmax(0,2fr)]",
      )}
    >
      <ReportSection
        head={
          <>
            <ReportHeading>{pmsText("Competition top")}</ReportHeading>
            <ReportHint
              text={pmsText(
                "Ranked by KPI turns in the picked period under the current filters. Equal turns share a rank. Shows the top 20; you are highlighted when listed.",
              )}
            />
          </>
        }
      >
        <Podium ranking={data.ranking} meId={data.meId} />
      </ReportSection>
      {hasRest ? (
        <ReportSection head={<ReportHeading>{pmsText("Ranks 4 - 20")}</ReportHeading>}>
          <RankList ranking={data.ranking} meId={data.meId} />
        </ReportSection>
      ) : null}
      <ReportSection
        head={
          <>
            <ReportHeading>{pmsText("Yours")}</ReportHeading>
            <ReportHint
              text={pmsText(
                "Your own numbers in the picked period under the company, project type, project and role filters. Click a number to list its turns.",
              )}
            />
          </>
        }
      >
        <MineMetrics data={data} open={open} />
      </ReportSection>
    </div>
  );
}
