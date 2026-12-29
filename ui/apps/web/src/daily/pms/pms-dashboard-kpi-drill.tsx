import { useEffect, useRef, useState } from "react";
import { pms } from "./pms-api";
import { Loader2 } from "lucide-react";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "../ui/overlays";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import { ticketUrl } from "./pms-queue-row-parts";
import { Pager } from "./pms-queue-sections";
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

const RESULT_TONE: Record<PmsKpiResult, string> = {
  paid: "text-callout-note",
  threshold: "text-muted-foreground",
  excluded: "text-destructive",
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

  const th = "px-2 py-1.5 text-left font-medium";
  return (
    <>
      <DialogTitle>{query.title}</DialogTitle>
      <DialogDescription>{data ? kpiTurnsText(data.total) : " "}</DialogDescription>
      {error ? <p className="text-xs text-destructive">{error}</p> : null}
      <div className="min-h-0 flex-1 overflow-auto">
        {data === null && !error ? (
          <div className="flex justify-center py-4">
            <Loader2 className="size-4 animate-spin text-muted-foreground" />
          </div>
        ) : null}
        {data ? (
          <table className="w-full text-xs">
            <thead className="sticky top-0 bg-background text-muted-foreground">
              <tr className="border-b border-border/50">
                <th className={th}>{translate("dashboard.kpi.drillTicket", "Ticket")}</th>
                <th className={th}>{translate("dashboard.kpi.drillPerson", "Employee / Role")}</th>
                <th className={th}>{translate("dashboard.kpi.drillMoment", "Judged at")}</th>
                <th className={cn(th, "text-right")}>
                  {translate("dashboard.kpi.drillClosedAt", "Finished at")}
                </th>
                {query.showPrice ? (
                  <th className={cn(th, "text-right")}>
                    {translate("dashboard.kpi.drillPrice", "KPI reward")}
                  </th>
                ) : null}
                <th className={th}>{translate("dashboard.kpi.drillResult", "Result")}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-border/50">
              {data.rows.map((turn) => (
                <tr
                  key={`${turn.id}-${turn.userId}-${turn.role}`}
                  className="cursor-pointer align-top hover:bg-muted/40 [&>td]:px-2 [&>td]:py-1.5"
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
                    <div className="flex items-center gap-2 text-2xs text-muted-foreground">
                      <span className="truncate">
                        {turn.number} ·{" "}
                        {[
                          turn.project || translate("dashboard.noProject", "No project"),
                          turn.company,
                        ]
                          .filter(Boolean)
                          .join(" - ")}
                      </span>
                      <PmsStatusBadge status={turn.status} options={statusOptions} />
                    </div>
                    <div className="truncate">{turn.title}</div>
                  </td>
                  <td className="whitespace-nowrap">
                    <div>{turn.personName || `#${turn.userId}`}</div>
                    <div className="text-muted-foreground">{turn.role}</div>
                  </td>
                  <td className="whitespace-nowrap tabular-nums">
                    <div>{dateTime(turn.moment)}</div>
                    <div className="text-muted-foreground">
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
                    <span className={RESULT_TONE[turn.result]}>{turn.resultLabel}</span>
                    {turn.reason ? (
                      <span className="text-muted-foreground">: {turn.reason}</span>
                    ) : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : null}
      </div>
      {data && data.total > data.pageSize ? (
        <div className="flex justify-end">
          <Pager
            page={data.page}
            pageCount={Math.ceil(data.total / data.pageSize)}
            onPage={setPage}
          />
        </div>
      ) : null}
    </>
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
      <DialogContent className="flex max-h-[calc(100vh-6rem)] flex-col sm:max-w-5xl">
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
      </DialogContent>
    </Dialog>
  );
}
