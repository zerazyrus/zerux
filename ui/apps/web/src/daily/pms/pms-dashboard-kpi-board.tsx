import { type ReactNode } from "react";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import {
  KpiAvatar,
  KpiHint,
  KpiMetric,
  kpiColumnLabel,
  kpiMoney,
  kpiPersonName,
  kpiTurnsText,
  type KpiOpen,
} from "./pms-dashboard-kpi-parts";
import type { PmsDashboardKpi, PmsDashboardKpiRankEntry } from "./pms-dashboard-kpi-types";

// Second, first, third from the left.
const PODIUM_PLACES = [1, 0, 2];
const STEP_HEIGHT = ["h-16", "h-11", "h-8"];
const MEDAL: Record<number, string> = {
  1: "bg-amber-400 text-amber-950",
  2: "bg-zinc-300 text-zinc-800",
  3: "bg-orange-300 text-orange-950",
};
const ME = "rounded-md bg-callout-note/10";

function Panel({
  title,
  hint,
  className,
  children,
}: {
  title: string;
  hint?: string;
  className?: string | undefined;
  children: ReactNode;
}) {
  return (
    <section className={cn("min-w-0 rounded-lg border border-border/50 p-3", className)}>
      <h4 className="mb-2 flex items-center gap-1.5 text-xs font-medium">
        {title}
        {hint ? <KpiHint text={hint} /> : null}
      </h4>
      {children}
    </section>
  );
}

function Person({ row }: { row: PmsDashboardKpiRankEntry }) {
  return (
    <span className="flex min-w-0 flex-col">
      <b className="truncate text-xs font-medium">{kpiPersonName(row)}</b>
      <span className="truncate text-3xs text-muted-foreground">{row.departmentLabel}</span>
    </span>
  );
}

/** Top three on steps sized by place; a place nobody holds keeps its step, dashed. */
function Podium({ ranking, meId }: { ranking: PmsDashboardKpiRankEntry[]; meId: string }) {
  if (ranking.length === 0) {
    return (
      <p className="py-6 text-center text-xs text-muted-foreground">
        {translate("empty", "Nothing here.")}
      </p>
    );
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
                  "flex items-start justify-center rounded-t-md border border-dashed border-border pt-1 text-sm text-muted-foreground",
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
                  "absolute -right-1 -bottom-1 flex size-5 items-center justify-center rounded-full text-3xs font-semibold ring-2 ring-background",
                  MEDAL[row.rank] ?? "bg-muted text-muted-foreground",
                )}
              >
                {row.rank}
              </span>
            </span>
            <span className="flex w-full justify-center px-1">
              <Person row={row} />
            </span>
            <span className="text-xs text-callout-note tabular-nums">
              {kpiTurnsText(row.paidTurns)}
            </span>
            <div
              className={cn(
                "mt-1 flex w-full items-start justify-center rounded-t-md pt-1 text-sm font-semibold",
                STEP_HEIGHT[place],
                place === 0 ? "bg-callout-note/20" : "bg-muted",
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
    <div className="gap-4 sm:columns-2">
      {ranking.slice(3).map((row) => (
        <div
          key={row.userId}
          className={cn("mb-1.5 break-inside-avoid px-1 py-1", row.userId === meId && ME)}
        >
          <div className="flex items-center gap-2">
            <span className="relative">
              <KpiAvatar name={kpiPersonName(row)} url={row.avatar} />
              <span className="absolute -right-1 -bottom-1 flex size-4 items-center justify-center rounded-full bg-muted text-3xs font-semibold ring-2 ring-background">
                {row.rank}
              </span>
            </span>
            <span className="min-w-0 flex-1">
              <Person row={row} />
            </span>
            <span className="shrink-0 text-xs tabular-nums">{kpiTurnsText(row.paidTurns)}</span>
          </div>
          <div className="mt-1 h-1 rounded-full bg-muted/60">
            <div
              className="h-1 rounded-full bg-callout-note"
              style={{ width: `${(row.paidTurns / max) * 100}%` }}
            />
          </div>
        </div>
      ))}
    </div>
  );
}

/** The user's own counters, one tile each; every non-zero count opens its own turns. */
function MineTiles({ data, open }: { data: PmsDashboardKpi; open: KpiOpen }) {
  const { me } = data;
  const mineIn = translate("dashboard.kpi.mineInHours", "KPI in hours");
  const mineOut = translate("dashboard.kpi.mineOutHours", "KPI out of hours");
  return (
    <div className="grid grid-cols-2 gap-2 sm:grid-cols-3">
      {data.paysReward ? (
        <KpiMetric
          label={kpiColumnLabel("kpiAmount")}
          value={kpiMoney(me.kpiAmount)}
          tone="amount"
          count={me.paidTurns}
          onClick={() => open(kpiColumnLabel("kpiAmount"), { mine: true, result: "paid" })}
        />
      ) : null}
      <KpiMetric
        label={translate("dashboard.kpi.mineRank", "Rank")}
        value={me.rank ? `#${me.rank}` : "-"}
        tone="primary"
        note={
          me.behind
            ? translate("dashboard.kpi.behind", "{{count}} turns to the next rank", {
                count: me.behind,
              })
            : undefined
        }
      />
      <KpiMetric label={kpiColumnLabel("ticketCount")} value={me.ticketCount} tone="neutral" />
      <KpiMetric
        label={kpiColumnLabel("totalTurns")}
        value={me.totalTurns}
        tone="neutral"
        count={me.totalTurns}
        onClick={() => open(kpiColumnLabel("totalTurns"), { mine: true })}
      />
      <KpiMetric
        label={kpiColumnLabel("excludedTurns")}
        value={me.excludedTurns}
        tone="danger"
        count={me.excludedTurns}
        onClick={() => open(kpiColumnLabel("excludedTurns"), { mine: true, result: "excluded" })}
      />
      <KpiMetric
        label={kpiColumnLabel("thresholdTurns")}
        value={me.thresholdTurns}
        tone="neutral"
        count={me.thresholdTurns}
        onClick={() => open(kpiColumnLabel("thresholdTurns"), { mine: true, result: "threshold" })}
      />
      <KpiMetric
        label={kpiColumnLabel("paidTurns")}
        value={me.paidTurns}
        tone="primary"
        count={me.paidTurns}
        onClick={() => open(kpiColumnLabel("paidTurns"), { mine: true, result: "paid" })}
      />
      <KpiMetric
        label={mineIn}
        value={me.inHoursTurns}
        tone="primary"
        count={me.inHoursTurns}
        onClick={() => open(mineIn, { mine: true, result: "paid", hours: "in" })}
      />
      <KpiMetric
        label={mineOut}
        value={me.outHoursTurns}
        tone="primary"
        count={me.outHoursTurns}
        onClick={() => open(mineOut, { mine: true, result: "paid", hours: "out" })}
      />
    </div>
  );
}

/** Competition top (podium + ranks 4 - 20) and the user's own tiles; nobody past the podium lets the tiles take the rest panel's place. */
export function KpiBoard({ data, open }: { data: PmsDashboardKpi; open: KpiOpen }) {
  const hasRest = data.ranking.length > 3;
  return (
    <div className="grid gap-3 lg:grid-cols-3">
      <Panel
        title={translate("dashboard.kpi.rankingTitle", "Competition top")}
        hint={translate(
          "dashboard.kpi.rankingHint",
          "Ranked by KPI turns in the picked period under the current filters. Equal turns share a rank. Shows the top 20; you are highlighted when listed.",
        )}
      >
        <Podium ranking={data.ranking} meId={data.meId} />
      </Panel>
      {hasRest ? (
        <Panel title={translate("dashboard.kpi.rankingRest", "Ranks 4 - 20")}>
          <RankList ranking={data.ranking} meId={data.meId} />
        </Panel>
      ) : null}
      <Panel
        title={translate("dashboard.kpi.mineTitle", "Yours")}
        hint={translate(
          "dashboard.kpi.mineHint",
          "Your own numbers in the picked period under the company, project type, project and role filters. Click a tile to list its turns.",
        )}
        className={hasRest ? undefined : "lg:col-span-2"}
      >
        <MineTiles data={data} open={open} />
      </Panel>
    </div>
  );
}
