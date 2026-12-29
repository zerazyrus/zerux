import { useEffect, useRef, useState, type ReactNode } from "react";
import { ArrowDown, ArrowUp, InfoIcon } from "lucide-react";
import { InlineButton } from "~/components/ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "~/components/ui/dialog";
import { Popover, PopoverPopup, PopoverTrigger } from "~/components/ui/popover";
import { Spinner } from "~/components/ui/spinner";
import { Toggle, ToggleGroup } from "~/components/ui/toggle-group";
import { cn } from "~/lib/utils";
import { pms } from "./pms-api";
import { pmsText } from "./pms-text";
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

/** Focus ring of the clickable rows, columns and metrics, which are not Buttons. */
export const FOCUS_RING =
  "outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring";

/** 2026-Q4 → Q4/26, 2026-10 → 10/26, 2026-W42 → W42/26, 2026 → 2026. */
export function bucketLabel(bucket: string): string {
  const [year = "", part] = bucket.split("-");
  return part ? `${part}/${year.slice(2)}` : bucket;
}

export function periodLabel(period: PmsDashboardPeriod): string {
  switch (period) {
    case "week":
      return pmsText("Week");
    case "quarter":
      return pmsText("Quarter");
    case "year":
      return pmsText("Year");
    case "month":
      return pmsText("Month");
  }
}

export function groupLabel(group: PmsDashboardReportGroup): string {
  switch (group) {
    case "project":
      return pmsText("Project");
    case "category":
      return pmsText("Category");
    case "type":
      return pmsText("Ticket type");
  }
}

export function typeLabel(type: PmsTicketType): string {
  switch (type) {
    case "bug":
      return pmsText("Bug");
    case "support":
      return pmsText("Support");
    case "request":
      return pmsText("Change request");
    case "other":
      return pmsText("Other");
  }
}

export function Change({ now, before }: { now: number; before: number }) {
  if (before === 0 || now === before) {
    return null;
  }
  const up = now > before;
  return (
    <span className="inline-flex items-center text-xs text-muted-foreground tabular-nums">
      {up ? <ArrowUp className="size-3.5" /> : <ArrowDown className="size-3.5" />}
      {Math.round((Math.abs(now - before) / before) * 100)}%
    </span>
  );
}

/** A labelled figure; with `onClick` it opens the records behind it. */
export function Metric({
  title,
  value,
  note,
  tone,
  onClick,
  children,
}: {
  title: string;
  value: ReactNode;
  note?: string | undefined;
  tone?: string | undefined;
  onClick?: (() => void) | undefined;
  children?: ReactNode;
}) {
  const body = (
    <>
      <span className="truncate text-xs text-muted-foreground" title={title}>
        {title}
      </span>
      <span className="flex items-baseline gap-1.5">
        <span className={cn("truncate text-base font-medium text-foreground tabular-nums", tone)}>
          {value}
        </span>
        {children}
      </span>
      {note ? (
        <span className="truncate text-2xs text-muted-foreground" title={note}>
          {note}
        </span>
      ) : null}
    </>
  );
  // The negative margin keeps the text of clickable and plain metrics on one line.
  const layout = "-mx-2 flex min-w-0 flex-col gap-0.5 rounded-md px-2 py-1";
  return onClick ? (
    <button
      type="button"
      onClick={onClick}
      className={cn(
        layout,
        "cursor-pointer text-left transition-colors hover:bg-accent",
        FOCUS_RING,
      )}
    >
      {body}
    </button>
  ) : (
    <div className={layout}>{body}</div>
  );
}

/** One block of a report: its heading or view switch, then the content. */
export function ReportSection({ head, children }: { head: ReactNode; children: ReactNode }) {
  return (
    <section className="flex min-w-0 flex-col gap-3">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">{head}</div>
      {children}
    </section>
  );
}

export function ReportHeading({ children }: { children: ReactNode }) {
  return <h3 className="text-sm font-medium text-foreground">{children}</h3>;
}

export function ReportHint({ text }: { text: string }) {
  return (
    <Popover>
      <PopoverTrigger openOnHover render={<InlineButton tone="muted" />} aria-label={text}>
        <InfoIcon className="size-3.5" aria-hidden />
      </PopoverTrigger>
      <PopoverPopup side="top" tooltipStyle className="max-w-80">
        {text}
      </PopoverPopup>
    </Popover>
  );
}

/** Switches what one report section shows. */
export function ReportTabs<T extends string>({
  value,
  options,
  onChange,
  ariaLabel,
}: {
  value: T;
  options: readonly { value: T; label: string }[];
  onChange: (value: T) => void;
  ariaLabel?: string | undefined;
}) {
  return (
    <ToggleGroup
      className="max-w-full flex-wrap"
      value={[value]}
      onValueChange={([picked]) => {
        const next = options.find((option) => option.value === picked);
        if (next) {
          onChange(next.value);
        }
      }}
      aria-label={ariaLabel}
    >
      {options.map((option) => (
        <Toggle key={option.value} value={option.value}>
          {option.label}
        </Toggle>
      ))}
    </ToggleGroup>
  );
}

export function ReportEmpty({ text }: { text?: string | undefined }) {
  return (
    <p className="py-6 text-center text-sm text-muted-foreground">
      {text ?? pmsText("Nothing here.")}
    </p>
  );
}

export function ReportError({ text }: { text: string }) {
  return <p className="text-xs break-words text-destructive-foreground">{text}</p>;
}

/** A share of 100 as a filled track. */
export function Meter({
  percent,
  color,
  className,
}: {
  percent: number;
  color: string;
  className?: string | undefined;
}) {
  return (
    <span className={cn("block h-1.5 overflow-hidden rounded-full bg-foreground/8", className)}>
      <span
        className={cn("block h-full rounded-full", color)}
        style={{ width: `${Math.min(100, percent)}%` }}
      />
    </span>
  );
}

/** Legend entry of a chart: a class color or the picklist's own color. */
export function LegendKey({
  label,
  className,
  color,
}: {
  label: string;
  className?: string | undefined;
  color?: string | null | undefined;
}) {
  return (
    <span className="flex items-center gap-1.5">
      <span
        aria-hidden
        className={cn("size-2 shrink-0 rounded-full", className)}
        style={color ? { backgroundColor: color } : undefined}
      />
      {label}
    </span>
  );
}

/** One column per shown period; clicking one picks it for the whole report. */
export function ChartColumn({
  bucket,
  picked,
  title,
  onPick,
  children,
}: {
  bucket: string;
  picked: string;
  title: string;
  onPick?: ((bucket: string) => void) | undefined;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      title={title}
      onClick={() => onPick?.(bucket)}
      className={cn(
        "flex h-full min-w-0 flex-1 cursor-pointer flex-col justify-end rounded-md px-0.5 pt-1 pb-0.5 transition-colors hover:bg-accent/50",
        bucket === picked && "bg-accent",
        FOCUS_RING,
      )}
    >
      <span className="flex min-h-0 w-full flex-1 items-end justify-center gap-0.5">
        {children}
      </span>
      <span
        className={cn(
          "mt-1 w-full truncate text-center text-2xs text-muted-foreground tabular-nums",
          bucket === picked && "font-medium text-foreground",
        )}
      >
        {bucketLabel(bucket)}
      </span>
    </button>
  );
}

/** One bar of a chart column with its figure on top; the children fill it. */
export function ChartBar({
  label,
  percent,
  children,
}: {
  label: string;
  /** Height against the tallest bar of the chart, 0 to 100. */
  percent: number;
  children: ReactNode;
}) {
  return (
    <span className="flex h-full w-full max-w-6 flex-col justify-end">
      <span className="text-center text-2xs text-muted-foreground tabular-nums">{label}</span>
      {/* The rest of the height is the figure's. */}
      <span
        className="flex w-full flex-col overflow-hidden rounded-t-sm"
        style={{ height: `${percent * 0.85}%` }}
      >
        {children}
      </span>
    </span>
  );
}

/** Dialog content shared by the drill-downs: title, count, scrolling rows and pages. */
export function DrillFrame({
  title,
  summary,
  error,
  data,
  onPage,
  children,
}: {
  title: string;
  /** Shown once the first page is in. */
  summary: string;
  error: string | null;
  data: { total: number; page: number; pageSize: number } | null;
  onPage: (page: number) => void;
  children: ReactNode;
}) {
  return (
    <>
      <DialogHeader>
        <DialogTitle>{title}</DialogTitle>
        <DialogDescription>{data ? summary : "\u00a0"}</DialogDescription>
      </DialogHeader>
      {/* No fade: it would dim the sticky column headings. */}
      <DialogPanel scrollFade={false}>
        {error ? <ReportError text={error} /> : null}
        {data === null && !error ? (
          <div className="flex justify-center py-6">
            <Spinner size="md" tone="muted" />
          </div>
        ) : null}
        {children}
      </DialogPanel>
      {data && data.total > data.pageSize ? (
        <DialogFooter variant="bare">
          <Pager
            page={data.page}
            pageCount={Math.ceil(data.total / data.pageSize)}
            onPage={onPage}
          />
        </DialogFooter>
      ) : null}
    </>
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
    <DrillFrame
      title={query.title}
      summary={pmsText("{{count}} tickets", { count: data?.total ?? 0 })}
      error={error}
      data={data}
      onPage={setPage}
    >
      {data ? (
        <div className="divide-y divide-border/50">
          {data.rows.map((row) => (
            <button
              key={row.id}
              type="button"
              className={cn(
                "flex w-full cursor-pointer items-center gap-3 px-2 py-2 text-left transition-colors hover:bg-accent/50",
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
                <span className="truncate text-sm text-foreground">{row.title}</span>
                <span className="truncate text-xs text-muted-foreground">
                  {row.number}
                  {row.project ? ` · ${row.project}` : ""}
                </span>
              </span>
              <PmsStatusBadge status={row.status} options={statusOptions} />
            </button>
          ))}
        </div>
      ) : null}
    </DrillFrame>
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
      <DialogPopup className="max-w-3xl">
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
      </DialogPopup>
    </Dialog>
  );
}
