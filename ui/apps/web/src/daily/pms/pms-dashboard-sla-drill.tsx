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
import { slaHours, slaStepLabel, type SlaDrillRequest } from "./pms-dashboard-sla-parts";
import type { PmsItem } from "./pms-types";
import type { PmsDashboardFilters } from "./pms-dashboard-types";
import type {
  PmsDashboardSlaDrill,
  PmsDashboardSlaDrillRow,
  PmsSlaStep,
} from "./pms-dashboard-sla-types";

/** `YYYY-MM-DD HH:mm` → `DD/MM HH:mm`. */
function doneAt(completed: string): string {
  return completed
    ? `${completed.slice(8, 10)}/${completed.slice(5, 7)} ${completed.slice(11, 16)}`
    : "";
}

/** Used against target of the drilled step, time past it and the whole-ticket SLA result. */
function StepCells({ row, step }: { row: PmsDashboardSlaDrillRow; step: PmsSlaStep }) {
  const steps = row.steps;
  const used = steps?.used[step] ?? 0;
  const target = steps?.target[step] ?? null;
  return (
    <>
      <span className="w-28 shrink-0 truncate text-muted-foreground" title={row.slaCategory}>
        {row.slaCategory}
      </span>
      <span className="w-40 shrink-0">
        {steps ? (
          <span className="flex flex-col gap-0.5">
            <span className="h-1.5 rounded-full bg-muted/60">
              <span
                className={cn(
                  "block h-1.5 rounded-full",
                  steps.late[step] ? "bg-destructive" : "bg-callout-note",
                )}
                style={{ width: `${target ? Math.min(100, (used / target) * 100) : 100}%` }}
              />
            </span>
            <span className="tabular-nums">
              {slaHours(used)} / {slaHours(target ?? 0)}
            </span>
          </span>
        ) : (
          <span className="text-muted-foreground">-</span>
        )}
      </span>
      <span className="w-16 shrink-0 text-right text-destructive tabular-nums">
        {steps?.past[step] ? slaHours(steps.past[step]) : ""}
      </span>
      <span className={cn("w-10 shrink-0 text-center", row.over && "text-destructive")}>
        {row.over
          ? translate("dashboard.sla.overShort", "Over")
          : translate("dashboard.sla.metShort", "Met")}
      </span>
    </>
  );
}

function DrillContent({
  request,
  filters,
  onClose,
  onOpen,
}: {
  request: SlaDrillRequest;
  filters: PmsDashboardFilters;
  onClose: () => void;
  onOpen: (item: PmsItem) => void;
}) {
  const status = usePmsStore((s) => s.status);
  const statusOptions = usePmsStore((s) => s.statusOptions.ticket);
  const baseUrl = status?.state === "connected" ? status.baseUrl : "";
  const [page, setPage] = useState(1);
  const [data, setData] = useState<PmsDashboardSlaDrill | null>(null);
  const [error, setError] = useState<string | null>(null);
  const latestRequest = useRef(0);
  const step = request.step;

  useEffect(() => {
    const call = ++latestRequest.current;
    setError(null);
    pms
      .dashboardSlaDrill({ ...request.query, filters, page })
      .then((next) => call === latestRequest.current && setData(next))
      .catch((err: unknown) => call === latestRequest.current && setError(pmsErrorText(err)));
  }, [request, filters, page]);

  return (
    <>
      <DialogTitle>{request.title}</DialogTitle>
      <DialogDescription>
        {data
          ? translate("dashboard.drillTotal", "{{count}} tickets", {
              count: data.total,
            })
          : " "}
      </DialogDescription>
      {error ? <p className="text-xs text-destructive">{error}</p> : null}
      {step && data?.rows.length ? (
        <div className="flex items-center gap-3 border-b border-border/50 px-1 pb-1.5 text-2xs text-muted-foreground">
          <span className="min-w-0 flex-1">{translate("dashboard.sla.ticket", "Ticket")}</span>
          <span className="w-28 shrink-0">
            {translate("dashboard.sla.byCategory", "SLA category")}
          </span>
          <span className="w-40 shrink-0">
            {translate("dashboard.sla.stepUse", "{{step}}: used / target", {
              step: slaStepLabel(step),
            })}
          </span>
          <span className="w-16 shrink-0 text-right">
            {translate("dashboard.sla.stepLate", "Late")}
          </span>
          <span className="w-10 shrink-0 text-center">SLA</span>
          <span className="w-20 shrink-0 text-right">
            {translate("dashboard.sla.completed", "Completed")}
          </span>
        </div>
      ) : null}
      <div className="min-h-0 flex-1 divide-y divide-border/50 overflow-y-auto text-xs">
        {data === null && !error ? (
          <div className="flex justify-center py-4">
            <Loader2 className="size-4 animate-spin text-muted-foreground" />
          </div>
        ) : null}
        {data?.rows.map((row) => (
          <button
            key={row.id}
            type="button"
            className="flex w-full items-center gap-3 px-1 py-2 text-left hover:bg-muted/40"
            onClick={() => {
              onClose();
              onOpen({
                kind: "ticket",
                id: row.id,
                number: row.number,
                title: row.title,
                status: row.status,
                priority: "",
                projectId: null,
                projectLabel: row.project || null,
                hours: 0,
                url: ticketUrl(baseUrl, row.id),
              });
            }}
          >
            <div className="min-w-0 flex-1">
              <div className="truncate text-2xs text-muted-foreground">
                {[
                  row.number,
                  [row.project || translate("dashboard.noProject", "No project"), row.company]
                    .filter(Boolean)
                    .join(" - "),
                  row.category,
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </div>
              <div className="truncate">{row.title}</div>
            </div>
            {step ? (
              <StepCells row={row} step={step} />
            ) : (
              <PmsStatusBadge status={row.status} options={statusOptions} />
            )}
            <span className="w-20 shrink-0 text-right text-muted-foreground tabular-nums">
              {doneAt(row.completed)}
            </span>
          </button>
        ))}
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

/** The tickets behind one count of the SLA view; opening one closes the dialog and shows the drawer. */
export function SlaDrillDialog({
  request,
  filters,
  onClose,
  onOpen,
}: {
  request: SlaDrillRequest | null;
  filters: PmsDashboardFilters;
  onClose: () => void;
  onOpen: (item: PmsItem) => void;
}) {
  return (
    <Dialog open={request !== null} onOpenChange={(open) => !open && onClose()}>
      <DialogContent
        className={cn(
          "flex max-h-[calc(100vh-6rem)] flex-col",
          request?.step ? "sm:max-w-4xl" : "sm:max-w-2xl",
        )}
      >
        {/* A new count starts again at page 1. */}
        {request ? (
          <DrillContent
            key={JSON.stringify(request.query)}
            request={request}
            filters={filters}
            onClose={onClose}
            onOpen={onOpen}
          />
        ) : null}
      </DialogContent>
    </Dialog>
  );
}
