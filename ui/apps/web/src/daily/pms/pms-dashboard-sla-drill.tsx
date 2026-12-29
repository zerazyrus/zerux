import { useEffect, useRef, useState } from "react";
import { pms } from "./pms-api";
import { Badge } from "~/components/ui/badge";
import { Dialog, DialogPopup } from "~/components/ui/dialog";
import { cn } from "~/lib/utils";
import { pmsText } from "./pms-text";
import { ticketUrl } from "./pms-queue-row-parts";
import { DrillFrame, FOCUS_RING, Meter } from "./pms-dashboard-report-parts";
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
      <span
        className="w-28 shrink-0 truncate text-xs text-muted-foreground"
        title={row.slaCategory}
      >
        {row.slaCategory}
      </span>
      <span className="w-40 shrink-0 text-xs">
        {steps ? (
          <span className="flex flex-col gap-1">
            <Meter
              percent={target ? (used / target) * 100 : 100}
              color={steps.late[step] ? "bg-destructive" : "bg-info"}
            />
            <span className="tabular-nums">
              {slaHours(used)} / {slaHours(target ?? 0)}
            </span>
          </span>
        ) : (
          <span className="text-muted-foreground">-</span>
        )}
      </span>
      <span className="w-16 shrink-0 text-right text-xs text-destructive-foreground tabular-nums">
        {steps?.past[step] ? slaHours(steps.past[step]) : ""}
      </span>
      <span className="flex w-12 shrink-0 justify-center">
        <Badge variant={row.over ? "error" : "success"}>
          {row.over ? pmsText("Over") : pmsText("Met")}
        </Badge>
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
    <DrillFrame
      title={request.title}
      summary={pmsText("{{count}} tickets", { count: data?.total ?? 0 })}
      error={error}
      data={data}
      onPage={setPage}
    >
      {data ? (
        <div className={cn(step && "min-w-3xl")}>
          {step && data.rows.length ? (
            <div className="sticky top-0 z-10 flex items-center gap-3 border-b border-border bg-popover px-2 py-2 text-xs text-muted-foreground">
              <span className="min-w-0 flex-1">{pmsText("Ticket")}</span>
              <span className="w-28 shrink-0">{pmsText("SLA category")}</span>
              <span className="w-40 shrink-0">
                {pmsText("{{step}}: used / target", {
                  step: slaStepLabel(step),
                })}
              </span>
              <span className="w-16 shrink-0 text-right">{pmsText("Late")}</span>
              <span className="w-12 shrink-0 text-center">SLA</span>
              <span className="w-24 shrink-0 text-right">{pmsText("Completed")}</span>
            </div>
          ) : null}
          {data.rows.map((row) => (
            <button
              key={row.id}
              type="button"
              className={cn(
                "flex w-full cursor-pointer items-center gap-3 border-b border-border/50 px-2 py-2 text-left text-sm transition-colors last:border-b-0 hover:bg-accent/50",
                FOCUS_RING,
              )}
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
              <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                <span className="truncate text-foreground">{row.title}</span>
                <span className="truncate text-xs text-muted-foreground">
                  {[
                    row.number,
                    [row.project || pmsText("No project"), row.company].filter(Boolean).join(" - "),
                    row.category,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </span>
              </span>
              {step ? (
                <StepCells row={row} step={step} />
              ) : (
                <PmsStatusBadge status={row.status} options={statusOptions} />
              )}
              <span className="w-24 shrink-0 text-right text-xs text-muted-foreground tabular-nums">
                {doneAt(row.completed)}
              </span>
            </button>
          ))}
        </div>
      ) : null}
    </DrillFrame>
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
      <DialogPopup className={request?.step ? "max-w-5xl" : "max-w-3xl"}>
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
      </DialogPopup>
    </Dialog>
  );
}
