import { useEffect, useRef, useState } from "react";
import { pms } from "./pms-api";
import { FolderKanban, Grid2x2, List, Loader2, Search } from "lucide-react";
import { translate } from "./pms-i18n";
import { Input } from "../ui/field";
import { PmsPicker, pmsStatusPicks } from "./pms-picker";
import { ToggleGroup, ToggleGroupItem } from "../ui/controls";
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
import { ListRow, ListHeader, Pager, Quadrant, ProjectGroup } from "./pms-queue-sections";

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
      <div className="flex items-center gap-2 border-b border-border/50 px-4 py-2.5">
        <div className="relative min-w-0 flex-1">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            value={search}
            onChange={(event) => setSearch(event.target.value)}
            placeholder={translate("searchTickets", "Search title or #number")}
            className="h-8 rounded-md border-border/50 bg-background pl-8 text-xs"
          />
        </div>
        <PmsPicker
          value={statusFilter}
          onChange={setStatusFilter}
          options={[
            { value: ALL_STATUSES, label: translate("allStatuses", "All statuses") },
            ...pmsStatusPicks(queue?.statuses ?? [], options),
          ]}
          className="w-44 shrink-0 text-xs"
        />
        <PmsPicker
          value={String(pageSize)}
          onChange={(value) => {
            localStorage.setItem(PAGE_SIZE_KEY, value);
            setPageSize(Number(value));
          }}
          options={PAGE_SIZE_CHOICES.map((size) => ({
            value: size,
            label: translate("dashboard.perPage", "{{count}} / page", {
              count: Number(size),
            }),
          }))}
          ariaLabel={translate("dashboard.rowsPerPage", "Rows per page")}
          className="w-28 shrink-0 text-xs"
        />
        {drill ? null : (
          <ToggleGroup
            type="single"
            value={layout}
            onValueChange={(value) => {
              if (value === "list" || value === "project" || value === "eisenhower") {
                localStorage.setItem(LAYOUT_KEY, value);
                setLayout(value);
              }
            }}
            aria-label={translate("layout.label", "Queue layout")}
            variant="outline"
            size="sm"
            className="shrink-0"
          >
            <ToggleGroupItem value="list">
              <List />
              {translate("layout.list", "List")}
            </ToggleGroupItem>
            <ToggleGroupItem value="project">
              <FolderKanban />
              {translate("layout.project", "By project")}
            </ToggleGroupItem>
            <ToggleGroupItem value="eisenhower">
              <Grid2x2 />
              {translate("layout.eisenhower", "Eisenhower")}
            </ToggleGroupItem>
          </ToggleGroup>
        )}
      </div>
      <div className="@container min-h-0 flex-1 overflow-y-auto">
        {shown?.layout === "eisenhower" ? (
          <div className="grid gap-4 p-4 @3xl:grid-cols-2">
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
              <div className="divide-y divide-border/50">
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
        {error ? <p className="px-4 py-3 text-xs break-words text-destructive">{error}</p> : null}
        {!loading && !error && shown && shown.layout !== "eisenhower" && shown.total === 0 ? (
          <p className="px-4 py-8 text-center text-sm text-muted-foreground">
            {translate("empty", "Nothing here.")}
          </p>
        ) : null}
        {loading ? (
          <div className="flex justify-center py-4">
            <Loader2 className="size-4 animate-spin text-muted-foreground" />
          </div>
        ) : null}
      </div>
      {shown && shown.layout !== "eisenhower" && shown.pageCount > 1 ? (
        <div className="flex h-9 items-center justify-end border-t border-border/50 px-4 text-muted-foreground">
          <Pager page={shown.page} pageCount={shown.pageCount} onPage={setPage} />
        </div>
      ) : null}
    </div>
  );
}
