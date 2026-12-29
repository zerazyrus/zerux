import { useEffect, useRef, useState } from "react";
import { pms } from "./pms-api";
import { Badge } from "~/components/ui/badge";
import { Dialog, DialogPopup } from "~/components/ui/dialog";
import { pmsText } from "./pms-text";
import { ticketUrl } from "./pms-queue-row-parts";
import { DrillFrame } from "./pms-dashboard-report-parts";
import { PmsStatusBadge } from "./pms-status-label";
import { pmsErrorText, usePmsStore } from "./pms-store";
import { kpiHoursLabel, kpiMoney, kpiTurnsText } from "./pms-dashboard-kpi-parts";
import type { PmsItem } from "./pms-types";
import type { PmsDashboardFilters } from "./pms-dashboard-types";
import type {
  PmsDashboardKpiDrill,
  PmsDashboardKpiDrillArgs,
  PmsKpiResult,
} from "./pms-dashboard-kpi-types";

export type KpiDrillQuery = Omit<PmsDashboardKpiDrillArgs, "filters" | "page"> & {
  title: string;
  /** KPI viewers see every amount; with a paid reward everyone sees their own. */
  showPrice: boolean;
};

const RESULT_TONE: Record<PmsKpiResult, "info" | "secondary" | "error"> = {
  paid: "info",
  threshold: "secondary",
  excluded: "error",
};

/** Y-m-d H:i:s → dd/mm/yyyy HH:mm. */
function dateTime(value: string): string {
  return value
    ? `${value.slice(8, 10)}/${value.slice(5, 7)}/${value.slice(0, 4)} ${value.slice(11, 16)}`
    : "";
}

function DrillContent({
  query,
  filters,
  onClose,
  onOpen,
}: {
  query: KpiDrillQuery;
  filters: PmsDashboardFilters;
  onClose: () => void;
  onOpen: (item: PmsItem) => void;
}) {
  const status = usePmsStore((s) => s.status);
  const statusOptions = usePmsStore((s) => s.statusOptions.ticket);
  const baseUrl = status?.state === "connected" ? status.baseUrl : "";
  const [page, setPage] = useState(1);
  const [data, setData] = useState<PmsDashboardKpiDrill | null>(null);
  const [error, setError] = useState<string | null>(null);
  const latestRequest = useRef(0);

  useEffect(() => {
    const request = ++latestRequest.current;
    setError(null);
    pms
      .dashboardKpiDrill({
        filters,
        bucket: query.bucket,
        user: query.user,
        role: query.role,
        hours: query.hours,
        result: query.result,
        mine: query.mine,
        page,
      })
      .then((next) => request === latestRequest.current && setData(next))
      .catch((err: unknown) => request === latestRequest.current && setError(pmsErrorText(err)));
  }, [query, filters, page]);

  return (
    <DrillFrame
      title={query.title}
      summary={kpiTurnsText(data?.total ?? 0)}
      error={error}
      data={data}
      onPage={setPage}
    >
      {data ? (
        <table className="w-full text-sm">
          <thead className="sticky top-0 z-10 bg-popover text-left text-xs text-muted-foreground">
            <tr className="border-b border-border [&>th]:p-2 [&>th]:font-normal [&>th]:whitespace-nowrap">
              <th>{pmsText("Ticket")}</th>
              <th>{pmsText("Employee / Role")}</th>
              <th>{pmsText("Judged at")}</th>
              <th className="text-right">{pmsText("Finished at")}</th>
              {query.showPrice ? <th className="text-right">{pmsText("KPI reward")}</th> : null}
              <th>{pmsText("Result")}</th>
            </tr>
          </thead>
          <tbody>
            {data.rows.map((turn) => (
              <tr
                key={`${turn.id}-${turn.userId}-${turn.role}`}
                className="cursor-pointer border-b border-border/50 align-top transition-colors hover:bg-accent/50 [&>td]:p-2"
                onClick={() => {
                  onClose();
                  onOpen({
                    kind: "ticket",
                    id: turn.id,
                    number: turn.number,
                    title: turn.title,
                    status: turn.status,
                    priority: "",
                    projectId: null,
                    projectLabel: turn.project || null,
                    hours: 0,
                    url: ticketUrl(baseUrl, turn.id),
                  });
                }}
              >
                <td className="max-w-72">
                  <div className="truncate text-foreground">{turn.title}</div>
                  <div className="mt-0.5 flex items-center gap-2 text-xs text-muted-foreground">
                    <span className="truncate">
                      {turn.number} ·{" "}
                      {[turn.project || pmsText("No project"), turn.company]
                        .filter(Boolean)
                        .join(" - ")}
                    </span>
                    <PmsStatusBadge status={turn.status} options={statusOptions} />
                  </div>
                </td>
                <td className="whitespace-nowrap">
                  <div>{turn.personName || `#${turn.userId}`}</div>
                  <div className="mt-0.5 text-xs text-muted-foreground">{turn.role}</div>
                </td>
                <td className="whitespace-nowrap tabular-nums">
                  <div>{dateTime(turn.moment)}</div>
                  <div className="mt-0.5 text-xs text-muted-foreground">
                    {kpiHoursLabel(turn.outOfHours ? "out" : "in")}
                  </div>
                </td>
                <td className="text-right whitespace-nowrap tabular-nums">
                  {dateTime(turn.closedAt)}
                </td>
                {query.showPrice ? (
                  <td className="text-right tabular-nums">{kpiMoney(turn.price)}</td>
                ) : null}
                <td className="whitespace-nowrap">
                  <Badge variant={RESULT_TONE[turn.result]}>{turn.resultLabel}</Badge>
                  {turn.reason ? (
                    <div className="mt-0.5 text-xs text-muted-foreground">{turn.reason}</div>
                  ) : null}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </DrillFrame>
  );
}

/** The turns behind one KPI count; opening a ticket closes the dialog and shows the drawer. */
export function KpiDrillDialog({
  query,
  filters,
  onClose,
  onOpen,
}: {
  query: KpiDrillQuery | null;
  filters: PmsDashboardFilters;
  onClose: () => void;
  onOpen: (item: PmsItem) => void;
}) {
  return (
    <Dialog open={query !== null} onOpenChange={(open) => !open && onClose()}>
      <DialogPopup className="max-w-5xl">
        {query ? (
          // A new count starts again at page 1.
          <DrillContent
            key={[
              query.title,
              query.bucket,
              query.user,
              query.role,
              query.hours,
              query.result,
              query.mine,
            ].join("|")}
            query={query}
            filters={filters}
            onClose={onClose}
            onOpen={onOpen}
          />
        ) : null}
      </DialogPopup>
    </Dialog>
  );
}
