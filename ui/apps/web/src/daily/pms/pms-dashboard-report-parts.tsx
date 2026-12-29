import { useEffect, useRef, useState, type ReactNode } from "react";
import { pms } from "./pms-api";
import { ArrowDown, ArrowUp, Loader2 } from "lucide-react";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "../ui/overlays";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import { ticketUrl } from "./pms-queue-row-parts";
import { Pager } from "./pms-queue-sections";
import { PmsStatusBadge } from "./pms-status-label";
import { pmsErrorText, usePmsStore } from "./pms-store";
import type { PmsItem } from "./pms-types";
import type {
  PmsDashboardDrill,
  PmsDashboardDrillArgs,
  PmsDashboardFilters,
  PmsDashboardPeriod,
  PmsDashboardReportGroup,
  PmsTicketType,
} from "./pms-dashboard-types";

export type DrillQuery = Omit<PmsDashboardDrillArgs, "filters" | "page"> & { title: string };

/** 2026-Q4 → Q4/26, 2026-10 → 10/26, 2026-W42 → W42/26, 2026 → 2026. */
export function bucketLabel(bucket: string): string {
  const [year = "", part] = bucket.split("-");
  return part ? `${part}/${year.slice(2)}` : bucket;
}

export function periodLabel(period: PmsDashboardPeriod): string {
  switch (period) {
    case "week":
      return translate("period.week", "Week");
    case "quarter":
      return translate("period.quarter", "Quarter");
    case "year":
      return translate("period.year", "Year");
    case "month":
      return translate("period.month", "Month");
  }
}

export function groupLabel(group: PmsDashboardReportGroup): string {
  switch (group) {
    case "project":
      return translate("dashboard.byProject", "Project");
    case "category":
      return translate("dashboard.byCategory", "Category");
    case "type":
      return translate("dashboard.byType", "Ticket type");
  }
}

export function typeLabel(type: PmsTicketType): string {
  switch (type) {
    case "bug":
      return translate("dashboard.typeBug", "Bug");
    case "support":
      return translate("dashboard.typeSupport", "Support");
    case "request":
      return translate("dashboard.typeRequest", "Change request");
    case "other":
      return translate("dashboard.typeOther", "Other");
  }
}

export function Change({ now, before }: { now: number; before: number }) {
  if (before === 0 || now === before) {
    return null;
  }
  const up = now > before;
  return (
    <span className="ml-1.5 inline-flex items-center text-[11px] text-muted-foreground">
      {up ? <ArrowUp className="size-3" /> : <ArrowDown className="size-3" />}
      {Math.round((Math.abs(now - before) / before) * 100)}%
    </span>
  );
}

export function Card({
  title,
  value,
  note,
  tone,
  onClick,
  children,
}: {
  title: string;
  value: number;
  note: string;
  tone?: string | undefined;
  onClick: () => void;
  children?: ReactNode;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="rounded-lg border border-border/50 px-3 py-2.5 text-left transition hover:bg-muted/40"
    >
      <div className={cn("text-xs text-muted-foreground", tone)}>{title}</div>
      <div className="mt-1 flex items-baseline">
        <span className={cn("text-2xl font-semibold tabular-nums", tone)}>{value}</span>
        {children}
      </div>
      <div className="mt-0.5 truncate text-[11px] text-muted-foreground">{note}</div>
    </button>
  );
}

function DrillContent({
  query,
  filters,
  onClose,
  onOpen,
}: {
  query: DrillQuery;
  filters: PmsDashboardFilters;
  onClose: () => void;
  onOpen: (item: PmsItem) => void;
}) {
  const status = usePmsStore((s) => s.status);
  const statusOptions = usePmsStore((s) => s.statusOptions.ticket);
  const baseUrl = status?.state === "connected" ? status.baseUrl : "";
  const [page, setPage] = useState(1);
  const [data, setData] = useState<PmsDashboardDrill | null>(null);
  const [error, setError] = useState<string | null>(null);
  const latestRequest = useRef(0);

  useEffect(() => {
    const request = ++latestRequest.current;
    setError(null);
    pms
      .dashboardDrill({
        filters,
        source: query.source,
        bucket: query.bucket,
        until: query.until,
        state: query.state,
        group: query.group,
        key: query.key,
        page,
      })
      .then((next) => request === latestRequest.current && setData(next))
      .catch((err: unknown) => request === latestRequest.current && setError(pmsErrorText(err)));
  }, [query, filters, page]);

  return (
    <>
      <DialogTitle>{query.title}</DialogTitle>
      <DialogDescription>
        {data
          ? translate("dashboard.drillTotal", "{{count}} tickets", {
              count: data.total,
            })
          : " "}
      </DialogDescription>
      {error ? <p className="text-xs text-destructive">{error}</p> : null}
      <div className="min-h-0 flex-1 divide-y divide-border/50 overflow-y-auto">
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
              <div className="text-[11px] text-muted-foreground">
                {row.number}
                {row.project ? ` · ${row.project}` : ""}
              </div>
              <div className="truncate text-xs">{row.title}</div>
            </div>
            <PmsStatusBadge status={row.status} options={statusOptions} />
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

/** The tickets behind one report count; opening one closes the dialog and shows the drawer. */
export function DrillDialog({
  query,
  filters,
  onClose,
  onOpen,
}: {
  query: DrillQuery | null;
  filters: PmsDashboardFilters;
  onClose: () => void;
  onOpen: (item: PmsItem) => void;
}) {
  return (
    <Dialog open={query !== null} onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="flex max-h-[calc(100vh-6rem)] flex-col sm:max-w-2xl">
        {query ? (
          // A new count starts again at page 1.
          <DrillContent
            key={[query.source, query.state, query.bucket, query.group, query.key].join("|")}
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
