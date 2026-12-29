import { useEffect, useRef, useState } from "react";
import { pms } from "./pms-api";
import { Loader2 } from "lucide-react";
import { Dialog, DialogContent, DialogHeader, DialogTitle } from "../ui/overlays";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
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
      return translate("metric.late", "Overdue");
    case "soon":
      return translate("metric.soon", "Due soon");
    case "sla_over":
      return translate("metric.slaOver", "Past SLA");
    case "sla_soon":
      return translate("metric.slaSoon", "Near SLA");
    case "stale":
      return translate("metric.stale", "Idle too long");
    case "missing":
      return translate("metric.missing", "Missing info");
    case "waitcus":
      return translate("metric.waitcus", "Waiting for customer");
    case "parked":
      return translate("metric.parked", "On hold / Follow up");
    case "all":
      return translate("metric.all", "To do");
  }
}

const METRIC_TONE: Partial<Record<PmsDashboardMetric, string>> = {
  late: "text-destructive",
  sla_over: "text-destructive",
  soon: "text-status-warning-text",
  sla_soon: "text-status-warning-text",
  stale: "text-status-warning-text",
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
  const chip =
    "shrink-0 rounded-md border border-border/50 px-1.5 py-0.5 text-2xs hover:bg-accent max-w-40 truncate";
  const restLabel = `+${rest.length}`;
  return (
    <span className="flex min-w-0 flex-wrap gap-1">
      {chips.slice(0, SHOWN_CHIPS).map((entry) => (
        <button
          key={entry.project}
          type="button"
          className={chip}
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
          {pmsProjectLabel(entry.project)} <span className="tabular-nums">{entry.count}</span>
        </button>
      ))}
      {rest.length > 0 ? (
        <button
          type="button"
          className={chip}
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
        </button>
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
    <section className="rounded-lg border border-border/50">
      <div className="overflow-x-auto">
        <table className="w-full text-xs">
          <thead className="text-muted-foreground">
            <tr className="border-b border-border/50">
              <th className="px-3 py-2 text-left font-medium">{title}</th>
              {kind === "user" ? (
                <th className="px-3 py-2 text-left font-medium">
                  {translate("dashboard.byProject", "Project")}
                </th>
              ) : null}
              {PMS_DASHBOARD_METRICS.map((metric) => (
                <th key={metric} className="px-3 py-2 text-right font-medium whitespace-nowrap">
                  {metricLabel(metric)}
                </th>
              ))}
            </tr>
          </thead>
          <tbody className="divide-y divide-border/50">
            {rows.map((row) => (
              <tr key={row.key} className="hover:bg-muted/40">
                <td className="max-w-64 truncate px-3 py-2">
                  <button
                    type="button"
                    className="max-w-full truncate text-left hover:underline"
                    title={translate("dashboard.filterTo", "Show only {{label}}", {
                      label: row.label,
                    })}
                    onClick={() => onPick(row.key)}
                  >
                    {row.label}
                  </button>
                </td>
                {kind === "user" ? (
                  <td className="px-3 py-2">
                    <ProjectChips row={row} onDrill={onDrill} />
                  </td>
                ) : null}
                {PMS_DASHBOARD_METRICS.map((metric) => (
                  <td key={metric} className="px-1 py-1 text-right tabular-nums">
                    {row.counts[metric] === 0 ? (
                      <span className="px-2 text-muted-foreground/50">0</span>
                    ) : (
                      <button
                        type="button"
                        className={cn(
                          "rounded px-2 py-1 tabular-nums hover:bg-accent",
                          METRIC_TONE[metric],
                        )}
                        onClick={() =>
                          onDrill({
                            drill: { type: "g", kind, value: row.key, metric },
                            title: `${row.label}, ${metricLabel(metric)}`,
                          })
                        }
                      >
                        {row.counts[metric]}
                      </button>
                    )}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </section>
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
      {error ? <p className="px-4 py-3 text-xs break-words text-destructive">{error}</p> : null}
      {loading && !data ? (
        <div className="flex justify-center py-6">
          <Loader2 className="size-4 animate-spin text-muted-foreground" />
        </div>
      ) : null}
      {data ? (
        <div className={cn("flex flex-col gap-4 p-4", loading && "opacity-60")}>
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-3 xl:grid-cols-9">
            {PMS_DASHBOARD_METRICS.map((metric) => (
              <button
                key={metric}
                type="button"
                disabled={data.kpis[metric] === 0}
                onClick={() =>
                  setDrill({ drill: { type: "k", value: metric }, title: metricLabel(metric) })
                }
                className="rounded-lg border border-border/50 px-3 py-2.5 text-left transition enabled:hover:bg-accent disabled:cursor-default"
              >
                <div className="truncate text-xs text-muted-foreground">{metricLabel(metric)}</div>
                <div
                  className={cn(
                    "mt-1 text-2xl font-semibold tabular-nums",
                    data.kpis[metric] > 0 && METRIC_TONE[metric],
                  )}
                >
                  {data.kpis[metric]}
                </div>
              </button>
            ))}
          </div>
          <GroupTable
            title={translate("dashboard.byEmployee", "Employee")}
            kind="user"
            rows={data.byUser}
            onPick={onPickUser}
            onDrill={setDrill}
          />
          <GroupTable
            title={translate("dashboard.byProject", "Project")}
            kind="project"
            rows={data.byProject.map((row) => ({ ...row, label: pmsProjectLabel(row.key) }))}
            onPick={onPickProject}
            onDrill={setDrill}
          />
        </div>
      ) : null}
      <Dialog open={drill !== null} onOpenChange={(open) => !open && setDrill(null)}>
        <DialogContent className="flex h-[calc(100vh-6rem)] flex-col gap-0 p-0 sm:max-w-5xl">
          <DialogHeader className="border-b border-border/50 px-4 py-3">
            <DialogTitle className="text-sm">{drill?.title}</DialogTitle>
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
        </DialogContent>
      </Dialog>
    </div>
  );
}
