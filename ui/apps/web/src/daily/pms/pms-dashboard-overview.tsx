import { useEffect, useRef, useState } from "react";
import { pms } from "./pms-api";
import { Badge } from "~/components/ui/badge";
import { InlineButton } from "~/components/ui/button";
import { Dialog, DialogPopup, DialogHeader, DialogTitle } from "~/components/ui/dialog";
import { Spinner } from "~/components/ui/spinner";
import { cn } from "~/lib/utils";
import { pmsText } from "./pms-text";
import { Metric, ReportError, ReportHeading, ReportSection } from "./pms-dashboard-report-parts";
import { pmsProjectLabel } from "./pms-queue-row-parts";
import { PmsQueueView } from "./pms-queue-view";
import { pmsErrorText } from "./pms-store";
import type { PmsItem } from "./pms-types";
import {
  PMS_DASHBOARD_METRICS,
  type PmsDashboardCounts,
  type PmsDashboardFilters,
  type PmsDashboardMetric,
  type PmsDashboardOverview,
  type PmsDashboardOverviewDrill,
  type PmsDashboardScope,
} from "./pms-dashboard-types";

// Project chips shown per employee before the rest fold into "+n".
const SHOWN_CHIPS = 3;

function metricLabel(metric: PmsDashboardMetric): string {
  switch (metric) {
    case "late":
      return pmsText("Overdue");
    case "soon":
      return pmsText("Due soon");
    case "sla_over":
      return pmsText("Past SLA");
    case "sla_soon":
      return pmsText("Near SLA");
    case "stale":
      return pmsText("Idle too long");
    case "missing":
      return pmsText("Missing info");
    case "waitcus":
      return pmsText("Waiting for customer");
    case "parked":
      return pmsText("On hold / Follow up");
    case "all":
      return pmsText("To do");
  }
}

const METRIC_TONE: Partial<Record<PmsDashboardMetric, string>> = {
  late: "text-destructive-foreground",
  sla_over: "text-destructive-foreground",
  soon: "text-warning-foreground",
  sla_soon: "text-warning-foreground",
  stale: "text-warning-foreground",
};

type Drill = { drill: PmsDashboardOverviewDrill; title: string };
type GroupRow = {
  key: string;
  label: string;
  counts: PmsDashboardCounts;
  chips?: { project: string; count: number }[];
};

function ProjectChips({ row, onDrill }: { row: GroupRow; onDrill: (drill: Drill) => void }) {
  const chips = row.chips ?? [];
  const rest = chips.slice(SHOWN_CHIPS);
  const restLabel = `+${rest.length}`;
  return (
    <span className="flex min-w-0 flex-wrap gap-1">
      {chips.slice(0, SHOWN_CHIPS).map((entry) => (
        <Badge
          key={entry.project}
          render={<button type="button" />}
          variant="outline"
          className="max-w-40"
          title={pmsProjectLabel(entry.project)}
          onClick={(event) => {
            event.stopPropagation();
            onDrill({
              drill: {
                type: "g",
                kind: "user",
                value: row.key,
                metric: "",
                project: entry.project,
              },
              title: `${row.label}, ${pmsProjectLabel(entry.project)}`,
            });
          }}
        >
          <span className="truncate">{pmsProjectLabel(entry.project)}</span>{" "}
          <span className="text-muted-foreground tabular-nums">{entry.count}</span>
        </Badge>
      ))}
      {rest.length > 0 ? (
        <Badge
          render={<button type="button" />}
          variant="outline"
          title={rest
            .map((entry) => `${pmsProjectLabel(entry.project)} (${entry.count})`)
            .join("\n")}
          onClick={(event) => {
            event.stopPropagation();
            onDrill({
              drill: {
                type: "g",
                kind: "user",
                value: row.key,
                metric: "",
                exclude: chips.slice(0, SHOWN_CHIPS).map((entry) => entry.project),
              },
              title: `${row.label}, ${restLabel}`,
            });
          }}
        >
          {restLabel}
        </Badge>
      ) : null}
    </span>
  );
}

function GroupTable({
  title,
  kind,
  rows,
  onPick,
  onDrill,
}: {
  title: string;
  kind: "user" | "project";
  rows: GroupRow[];
  onPick: (key: string) => void;
  onDrill: (drill: Drill) => void;
}) {
  if (rows.length === 0) {
    return null;
  }
  return (
    <ReportSection head={<ReportHeading>{title}</ReportHeading>}>
      <div className="overflow-x-auto">
        <table className="w-full text-sm">
          <thead>
            <tr className="border-b border-border text-xs text-muted-foreground">
              <th className="py-2 pr-3 pl-2 text-left font-normal">{title}</th>
              {kind === "user" ? (
                <th className="px-3 py-2 text-left font-normal">{pmsText("Project")}</th>
              ) : null}
              {PMS_DASHBOARD_METRICS.map((metric) => (
                <th
                  key={metric}
                  className="py-2 pl-4 text-right font-normal whitespace-nowrap last:pr-2"
                >
                  {metricLabel(metric)}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => (
              <tr
                key={row.key}
                className="border-b border-border/50 transition-colors hover:bg-accent/50"
              >
                <td className="max-w-64 py-2 pr-3 pl-2">
                  <InlineButton
                    className="max-w-full font-normal"
                    title={pmsText("Show only {{label}}", {
                      label: row.label,
                    })}
                    onClick={() => onPick(row.key)}
                  >
                    <span className="truncate">{row.label}</span>
                  </InlineButton>
                </td>
                {kind === "user" ? (
                  <td className="px-3 py-2">
                    <ProjectChips row={row} onDrill={onDrill} />
                  </td>
                ) : null}
                {PMS_DASHBOARD_METRICS.map((metric) => (
                  <td key={metric} className="py-2 pl-4 text-right tabular-nums last:pr-2">
                    {row.counts[metric] === 0 ? (
                      <span className="text-muted-foreground/50">0</span>
                    ) : (
                      <InlineButton
                        className={cn("font-normal", METRIC_TONE[metric])}
                        onClick={() =>
                          onDrill({
                            drill: { type: "g", kind, value: row.key, metric },
                            title: `${row.label}, ${metricLabel(metric)}`,
                          })
                        }
                      >
                        {row.counts[metric]}
                      </InlineButton>
                    )}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </ReportSection>
  );
}

/** "Tổng quan" of the Ticket Dashboard: open-ticket KPIs and the employee and project tables; counts open their tickets. */
export function PmsDashboardOverviewView({
  filters,
  onScope,
  onOpen,
  reloadKey,
  onPickProject,
  onPickUser,
}: {
  filters: PmsDashboardFilters;
  onScope: (scope: PmsDashboardScope) => void;
  onOpen: (item: PmsItem) => void;
  reloadKey: number;
  onPickProject: (project: string) => void;
  onPickUser: (userId: string) => void;
}) {
  const [data, setData] = useState<PmsDashboardOverview | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [drill, setDrill] = useState<Drill | null>(null);
  const latestRequest = useRef(0);

  useEffect(() => {
    const request = ++latestRequest.current;
    setLoading(true);
    setError(null);
    pms
      .dashboardOverview(filters)
      .then((next) => {
        if (request === latestRequest.current) {
          setData(next);
          onScope(next.scope);
        }
      })
      .catch((err: unknown) => request === latestRequest.current && setError(pmsErrorText(err)))
      .finally(() => request === latestRequest.current && setLoading(false));
  }, [filters, reloadKey, onScope]);

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      {error ? (
        <div className="px-5 pt-4 sm:px-6">
          <ReportError text={error} />
        </div>
      ) : null}
      {loading && !data ? (
        <div className="flex justify-center py-8">
          <Spinner size="md" tone="muted" />
        </div>
      ) : null}
      {data ? (
        <div
          className={cn(
            "flex flex-col gap-6 px-5 py-5 transition-opacity sm:px-6",
            loading && "opacity-60",
          )}
        >
          <div className="grid grid-cols-2 gap-x-6 gap-y-3 sm:grid-cols-3 lg:grid-cols-5 xl:grid-cols-9">
            {PMS_DASHBOARD_METRICS.map((metric) => (
              <Metric
                key={metric}
                title={metricLabel(metric)}
                value={data.kpis[metric]}
                tone={data.kpis[metric] > 0 ? METRIC_TONE[metric] : "text-muted-foreground"}
                onClick={
                  data.kpis[metric] > 0
                    ? () =>
                        setDrill({
                          drill: { type: "k", value: metric },
                          title: metricLabel(metric),
                        })
                    : undefined
                }
              />
            ))}
          </div>
          <GroupTable
            title={pmsText("Employee")}
            kind="user"
            rows={data.byUser}
            onPick={onPickUser}
            onDrill={setDrill}
          />
          <GroupTable
            title={pmsText("Project")}
            kind="project"
            rows={data.byProject.map((row) => ({ ...row, label: pmsProjectLabel(row.key) }))}
            onPick={onPickProject}
            onDrill={setDrill}
          />
        </div>
      ) : null}
      <Dialog open={drill !== null} onOpenChange={(open) => !open && setDrill(null)}>
        {/* The queue scrolls itself, so the popup keeps one height while pages load. */}
        <DialogPopup className="h-[calc(100dvh-6rem)] max-w-5xl">
          <DialogHeader className="pb-3">
            <DialogTitle>{drill?.title}</DialogTitle>
          </DialogHeader>
          {drill ? (
            <PmsQueueView
              filters={filters}
              onScope={onScope}
              onOpen={(item) => {
                setDrill(null);
                onOpen(item);
              }}
              reloadKey={reloadKey}
              drill={drill.drill}
            />
          ) : null}
        </DialogPopup>
      </Dialog>
    </div>
  );
}
