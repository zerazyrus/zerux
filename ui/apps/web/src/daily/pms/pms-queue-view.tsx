import { useEffect, useRef, useState } from "react";
import { pms } from "./pms-api";
import { SearchIcon } from "lucide-react";
import { pmsText } from "./pms-text";
import { InputGroup, InputGroupAddon, InputGroupInput } from "~/components/ui/input-group";
import { ToggleGroup, Toggle } from "~/components/ui/toggle-group";
import { Spinner } from "~/components/ui/spinner";
import { PmsPicker, pmsStatusPicks } from "./pms-picker";

import type { PmsItem } from "./pms-types";
import {
  PMS_DASHBOARD_DEFAULT_PAGE_SIZE,
  PMS_DASHBOARD_PAGE_SIZES,
  type PmsDashboardFilters,
  type PmsDashboardOverviewDrill,
  type PmsDashboardScope,
  type PmsQuadrant,
  type PmsQueue,
  type PmsQueueLayout,
} from "./pms-dashboard-types";
import { pmsErrorText, storedChoice, usePmsStore } from "./pms-store";
import { toItem } from "./pms-queue-row-parts";
import {
  QUEUE_GROUP_CLASS,
  ListRow,
  ListHeader,
  Pager,
  Quadrant,
  ProjectGroup,
} from "./pms-queue-sections";

const LAYOUT_KEY = "zerux:pms:queueLayout";
const PAGE_SIZE_KEY = "zerux:pms:queuePageSize";
const PAGE_SIZE_CHOICES = PMS_DASHBOARD_PAGE_SIZES.map(String);
const ALL_STATUSES = "__all__";

/** "Chi tiết" of the Ticket Dashboard: the open tickets under the filters, ranked as PMS ranks them. */
export function PmsQueueView({
  filters,
  onScope,
  onOpen,
  reloadKey,
  drill,
}: {
  filters: PmsDashboardFilters;
  onScope: (scope: PmsDashboardScope) => void;
  onOpen: (item: PmsItem) => void;
  reloadKey: number;
  /** Only the tickets behind one overview count, as a plain list. */
  drill?: PmsDashboardOverviewDrill;
}) {
  const status = usePmsStore((s) => s.status);
  const options = usePmsStore((s) => s.statusOptions.ticket);
  const loadStatusOptions = usePmsStore((s) => s.loadStatusOptions);
  const baseUrl = status?.state === "connected" ? status.baseUrl : "";
  const [storedLayout, setLayout] = useState<PmsQueueLayout>(
    () => (localStorage.getItem(LAYOUT_KEY) as PmsQueueLayout | null) ?? "eisenhower",
  );
  const layout = drill ? "list" : storedLayout;
  const [pageSize, setPageSize] = useState(() =>
    Number(storedChoice(PAGE_SIZE_KEY, PAGE_SIZE_CHOICES, String(PMS_DASHBOARD_DEFAULT_PAGE_SIZE))),
  );
  const [statusFilter, setStatusFilter] = useState(ALL_STATUSES);
  const [search, setSearch] = useState("");
  const [keyword, setKeyword] = useState("");
  const [page, setPage] = useState(1);
  const [quadrantPages, setQuadrantPages] = useState<Partial<Record<PmsQuadrant, number>>>({});
  const [queue, setQueue] = useState<PmsQueue | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const latestRequest = useRef(0);

  useEffect(() => {
    void loadStatusOptions("ticket").catch(() => undefined);
  }, [loadStatusOptions]);

  useEffect(() => {
    const timer = setTimeout(() => setKeyword(search), 300);
    return () => clearTimeout(timer);
  }, [search]);

  // Any filter change resets paging.
  useEffect(() => {
    setPage(1);
    setQuadrantPages({});
  }, [filters, layout, statusFilter, keyword, pageSize, drill]);

  useEffect(() => {
    const request = ++latestRequest.current;
    setLoading(true);
    setError(null);
    pms
      .queue({
        filters,
        layout,
        keyword,
        status: statusFilter === ALL_STATUSES ? "" : statusFilter,
        page,
        quadrantPages,
        pageSize,
        ...(drill ? { drill } : {}),
      })
      .then((next) => {
        if (request === latestRequest.current) {
          setQueue(next);
          onScope(next.scope);
        }
      })
      .catch((err: unknown) => request === latestRequest.current && setError(pmsErrorText(err)))
      .finally(() => request === latestRequest.current && setLoading(false));
  }, [
    filters,
    layout,
    statusFilter,
    keyword,
    page,
    quadrantPages,
    pageSize,
    drill,
    reloadKey,
    onScope,
  ]);

  // The previous layout's buckets render wrongly in the new one until its data arrives.
  const shown = queue?.layout === layout ? queue : null;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 flex-wrap items-center gap-2 px-5 pt-3 sm:px-6">
        <InputGroup className="min-w-48 flex-1">
          <InputGroupAddon>
            <SearchIcon />
          </InputGroupAddon>
          <InputGroupInput
            size="sm"
            type="search"
            value={search}
            onChange={(event) => setSearch(event.target.value)}
            placeholder={pmsText("Search title or #number")}
          />
        </InputGroup>
        <PmsPicker
          value={statusFilter}
          onChange={setStatusFilter}
          options={[
            { value: ALL_STATUSES, label: pmsText("All statuses") },
            ...pmsStatusPicks(queue?.statuses ?? [], options),
          ]}
          className="w-40 shrink-0"
        />
        <PmsPicker
          value={String(pageSize)}
          onChange={(value) => {
            localStorage.setItem(PAGE_SIZE_KEY, value);
            setPageSize(Number(value));
          }}
          options={PAGE_SIZE_CHOICES.map((size) => ({
            value: size,
            label: pmsText("{{count}} / page", {
              count: Number(size),
            }),
          }))}
          ariaLabel={pmsText("Rows per page")}
          className="w-28 shrink-0"
        />
        {drill ? null : (
          <ToggleGroup
            value={[layout]}
            onValueChange={([value]) => {
              if (value === "list" || value === "project" || value === "eisenhower") {
                localStorage.setItem(LAYOUT_KEY, value);
                setLayout(value);
              }
            }}
            aria-label={pmsText("Queue layout")}
            className="shrink-0"
          >
            <Toggle value="list">{pmsText("List")}</Toggle>
            <Toggle value="project">{pmsText("By project")}</Toggle>
            <Toggle value="eisenhower">{pmsText("Eisenhower")}</Toggle>
          </ToggleGroup>
        )}
      </div>
      <div className="@container min-h-0 flex-1 overflow-y-auto px-5 py-4 sm:px-6">
        {shown?.layout === "eisenhower" ? (
          <div className="grid gap-x-6 gap-y-8 @3xl:grid-cols-2">
            {shown.buckets.map((bucket) => (
              <Quadrant
                key={bucket.key}
                queue={shown}
                bucket={bucket}
                baseUrl={baseUrl}
                onOpen={onOpen}
                page={quadrantPages[bucket.key as PmsQuadrant] ?? 1}
                onPage={(next) =>
                  setQuadrantPages((current) => ({ ...current, [bucket.key]: next }))
                }
              />
            ))}
          </div>
        ) : shown ? (
          <>
            <ListHeader />
            {shown.layout === "project" ? (
              shown.buckets.map((bucket) => (
                <ProjectGroup key={bucket.key} bucket={bucket} baseUrl={baseUrl} onOpen={onOpen} />
              ))
            ) : (
              <div className={QUEUE_GROUP_CLASS}>
                {shown.buckets.flatMap((bucket) =>
                  bucket.rows.map((row) => (
                    <ListRow
                      key={row.id}
                      row={row}
                      baseUrl={baseUrl}
                      onOpen={() => onOpen(toItem(row, baseUrl))}
                    />
                  )),
                )}
              </div>
            )}
          </>
        ) : null}
        {error ? (
          <p className="py-3 text-xs break-words text-destructive-foreground">{error}</p>
        ) : null}
        {!loading && !error && shown && shown.layout !== "eisenhower" && shown.total === 0 ? (
          <p className="py-12 text-center text-sm text-muted-foreground">
            {pmsText("Nothing here.")}
          </p>
        ) : null}
        {loading ? (
          <div className="flex justify-center py-4">
            <Spinner size="md" tone="muted" />
          </div>
        ) : null}
      </div>
      {shown && shown.layout !== "eisenhower" && shown.pageCount > 1 ? (
        <div className="flex h-10 shrink-0 items-center justify-end border-t px-5 text-muted-foreground sm:px-6">
          <Pager page={shown.page} pageCount={shown.pageCount} onPage={setPage} />
        </div>
      ) : null}
    </div>
  );
}
