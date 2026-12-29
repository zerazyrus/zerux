import { useState } from "react";
import { ChevronDown, ChevronLeft, ChevronRight } from "lucide-react";
import { pmsText } from "./pms-text";
import { Badge } from "~/components/ui/badge";
import { Button } from "~/components/ui/button";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "~/components/ui/collapsible";

import { cn } from "~/lib/utils";
import type { PmsItem } from "./pms-types";
import type { PmsQueue, PmsQueueBucket, PmsQueueRow } from "./pms-dashboard-types";
import { PmsStatusBadge } from "./pms-status-label";
import { usePmsStore } from "./pms-store";
import {
  priorityLabel,
  pmsProjectLabel,
  priorityTone,
  nextAction,
  quadrantStyle,
  toItem,
  DueText,
  IdleText,
  SlaTag,
  ImportanceChip,
  OpenInPms,
  RowHeading,
} from "./pms-queue-row-parts";

/** Rows of one group, in the card the settings and lists use. */
export const QUEUE_GROUP_CLASS =
  "overflow-hidden rounded-xl border border-border/60 bg-card/40 *:not-first:border-t *:not-first:border-border/50";

// Desktop columns: ticket, status, priority, next step, due + SLA, idle, actions.
export const LIST_COLUMNS =
  "@4xl:grid-cols-[minmax(0,1fr)_9rem_11rem_minmax(0,12rem)_8.5rem_3rem_2rem] @4xl:gap-4";

/** A dashboard row: full columns on wide panes, a stacked summary when the detail pane is open. */
export function ListRow({
  row,
  baseUrl,
  onOpen,
}: {
  row: PmsQueueRow;
  baseUrl: string;
  onOpen: () => void;
}) {
  const options = usePmsStore((s) => s.statusOptions.ticket);
  const action = nextAction(row.status);
  return (
    <div
      role="button"
      tabIndex={0}
      onClick={onOpen}
      onKeyDown={(event) => {
        if (event.target === event.currentTarget && (event.key === "Enter" || event.key === " ")) {
          event.preventDefault();
          onOpen();
        }
      }}
      className={cn(
        "group/row grid cursor-pointer grid-cols-[minmax(0,1fr)_auto] items-center gap-3 px-4 py-2.5 text-left outline-none hover:bg-accent/50 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset",
        LIST_COLUMNS,
      )}
    >
      <div className="min-w-0">
        <RowHeading row={row} />
        <div className="mt-1.5 flex min-w-0 flex-wrap items-center gap-1.5 text-2xs @4xl:!hidden">
          <PmsStatusBadge status={row.status} options={options} />
          {row.priority ? (
            <Badge variant={priorityTone(row.priority)}>{priorityLabel(row.priority)}</Badge>
          ) : null}
          <DueText row={row} />
          <SlaTag row={row} />
          {action ? <span className="truncate text-muted-foreground">→ {action}</span> : null}
        </div>
      </div>
      <div className="min-w-0 @max-4xl:!hidden">
        <PmsStatusBadge status={row.status} options={options} />
      </div>
      <div className="flex min-w-0 flex-wrap gap-1 @max-4xl:!hidden">
        {row.priority ? (
          <Badge variant={priorityTone(row.priority)}>{priorityLabel(row.priority)}</Badge>
        ) : null}
        <ImportanceChip row={row} />
      </div>
      <span className="min-w-0 text-xs text-foreground @max-4xl:!hidden">{action ?? "—"}</span>
      <div className="flex min-w-0 flex-col gap-0.5 text-xs @max-4xl:!hidden">
        <DueText row={row} />
        <SlaTag row={row} className="text-2xs" />
      </div>
      <IdleText row={row} className="text-right text-xs @max-4xl:!hidden" />
      <div className="flex justify-end">
        <OpenInPms row={row} baseUrl={baseUrl} />
      </div>
    </div>
  );
}

export function ListHeader() {
  const cell = "text-xs text-muted-foreground";
  return (
    <div className={cn("grid items-center px-4 pb-2 @max-4xl:!hidden", LIST_COLUMNS)}>
      <span className={cell}>{pmsText("Ticket")}</span>
      <span className={cell}>{pmsText("Status")}</span>
      <span className={cell}>{pmsText("Priority / importance")}</span>
      <span className={cell}>{pmsText("Next step")}</span>
      <span className={cell}>{pmsText("Due")}</span>
      <span className={cn(cell, "text-right")}>{pmsText("Idle")}</span>
      <span />
    </div>
  );
}

/** A compact card for the Eisenhower grid, where columns would not fit. */
export function QuadrantRow({
  row,
  baseUrl,
  onOpen,
}: {
  row: PmsQueueRow;
  baseUrl: string;
  onOpen: () => void;
}) {
  const options = usePmsStore((s) => s.statusOptions.ticket);
  const action = nextAction(row.status);
  return (
    <div
      role="button"
      tabIndex={0}
      onClick={onOpen}
      onKeyDown={(event) => {
        if (event.target === event.currentTarget && (event.key === "Enter" || event.key === " ")) {
          event.preventDefault();
          onOpen();
        }
      }}
      className="group/row flex cursor-pointer gap-3 px-4 py-2.5 outline-none hover:bg-accent/50 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
    >
      <div className="min-w-0 flex-1">
        <RowHeading row={row} />
        {action ? <p className="mt-1 truncate text-2xs text-muted-foreground">→ {action}</p> : null}
      </div>
      <div className="flex shrink-0 flex-col items-end gap-1 text-2xs">
        <PmsStatusBadge status={row.status} options={options} />
        <DueText row={row} />
        <SlaTag row={row} />
        <OpenInPms row={row} baseUrl={baseUrl} />
      </div>
    </div>
  );
}

export function Pager({
  page,
  pageCount,
  onPage,
}: {
  page: number;
  pageCount: number;
  onPage: (page: number) => void;
}) {
  if (pageCount <= 1) {
    return null;
  }
  return (
    <span className="flex items-center gap-0.5 text-xs tabular-nums">
      <Button
        type="button"
        variant="ghost"
        size="icon-xs"
        disabled={page <= 1}
        aria-label={pmsText("Previous page")}
        onClick={() => onPage(page - 1)}
      >
        <ChevronLeft />
      </Button>
      {page}/{pageCount}
      <Button
        type="button"
        variant="ghost"
        size="icon-xs"
        disabled={page >= pageCount}
        aria-label={pmsText("Next page")}
        onClick={() => onPage(page + 1)}
      >
        <ChevronRight className="size-3.5" />
      </Button>
    </span>
  );
}

export function Quadrant({
  queue,
  bucket,
  page,
  onPage,
  onOpen,
  baseUrl,
}: {
  queue: PmsQueue;
  bucket: PmsQueueBucket;
  page: number;
  onPage: (page: number) => void;
  onOpen: (item: PmsItem) => void;
  baseUrl: string;
}) {
  const style = quadrantStyle(bucket.key);
  const Icon = style.icon;
  return (
    <section className="flex min-w-0 flex-col gap-2">
      <header className="flex items-baseline gap-2 px-1">
        <Icon className={cn("size-4 shrink-0 self-center", style.tone)} />
        <h3 className="shrink-0 text-sm font-medium text-foreground">{style.title}</h3>
        <span className="text-xs text-muted-foreground tabular-nums">{bucket.total}</span>
        <p className="min-w-0 flex-1 truncate text-xs text-muted-foreground">{style.hint}</p>
        {bucket.late > 0 ? (
          <Badge variant="error" className="self-center">
            {pmsText("{{count}} late", { count: bucket.late })}
          </Badge>
        ) : null}
      </header>
      {bucket.rows.length === 0 ? (
        <p className="rounded-xl border border-dashed border-border/60 px-4 py-6 text-center text-xs text-muted-foreground">
          {pmsText("No tickets")}
        </p>
      ) : (
        <div className={QUEUE_GROUP_CLASS}>
          {bucket.rows.map((row) => (
            <QuadrantRow
              key={row.id}
              row={row}
              baseUrl={baseUrl}
              onOpen={() => onOpen(toItem(row, baseUrl))}
            />
          ))}
        </div>
      )}
      <div className="flex justify-end empty:hidden">
        <Pager page={page} pageCount={Math.ceil(bucket.total / queue.pageSize)} onPage={onPage} />
      </div>
    </section>
  );
}

export function ProjectGroup({
  bucket,
  onOpen,
  baseUrl,
}: {
  bucket: PmsQueueBucket;
  onOpen: (item: PmsItem) => void;
  baseUrl: string;
}) {
  const [open, setOpen] = useState(true);
  return (
    <Collapsible open={open} onOpenChange={setOpen} className="not-last:mb-4">
      <CollapsibleTrigger className="flex h-8 w-full items-center gap-2 rounded-md px-2 text-left outline-none hover:bg-accent/50 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset">
        {open ? (
          <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" />
        ) : (
          <ChevronRight className="size-3.5 shrink-0 text-muted-foreground" />
        )}
        <span className="min-w-0 truncate text-sm font-medium text-foreground">
          {bucket.key ? pmsProjectLabel(bucket.key) : pmsText("No project")}
        </span>
        <span className="shrink-0 text-xs text-muted-foreground tabular-nums">{bucket.total}</span>
        {bucket.late > 0 ? (
          <Badge variant="error">{pmsText("{{count}} late", { count: bucket.late })}</Badge>
        ) : null}
      </CollapsibleTrigger>
      <CollapsiblePanel>
        <div className={cn(QUEUE_GROUP_CLASS, "mt-1")}>
          {bucket.rows.map((row) => (
            <ListRow
              key={row.id}
              row={row}
              baseUrl={baseUrl}
              onOpen={() => onOpen(toItem(row, baseUrl))}
            />
          ))}
        </div>
      </CollapsiblePanel>
    </Collapsible>
  );
}
