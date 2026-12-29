import { useEffect, useRef, useState } from "react";
import { pms } from "./pms-api";
import { Loader2 } from "lucide-react";
import { ToggleGroup, ToggleGroupItem } from "../ui/controls";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import { pmsProjectLabel } from "./pms-queue-row-parts";
import { Pager } from "./pms-queue-sections";
import {
  bucketLabel,
  Card,
  Change,
  DrillDialog,
  groupLabel,
  typeLabel,
  type DrillQuery,
} from "./pms-dashboard-report-parts";
import { REPORT_COLUMNS, ReportTable, type ReportColumn } from "./pms-dashboard-volume-table";
import {
  BugList,
  CHART_MODES,
  FlowChart,
  prioritySeries,
  SeriesKey,
  StackChart,
  StandingNote,
  typeSeries,
  type ChartMode,
} from "./pms-dashboard-volume-parts";
import type { PmsDashboardReportViewProps } from "./pms-dashboard-report-view-props";
import { pmsErrorText, storedChoice } from "./pms-store";
import {
  PMS_DASHBOARD_REPORT_GROUPS,
  PMS_NO_PROJECT,
  PMS_TICKET_TYPES,
  type PmsBugGroup,
  type PmsDashboardReport,
  type PmsDashboardReportGroup,
  type PmsDashboardReportRow,
} from "./pms-dashboard-types";

const GROUP_KEY = "zerux:pms:reportGroup";
const SORT_KEY = "zerux:pms:reportSort";
const CHART_KEY = "zerux:pms:reportChart";
// Report.js PAGE_SIZE.
const TABLE_PAGE_SIZE = 10;

/** "Tiếp nhận & hoàn thành": tickets created and completed per period, bug origins, and the table per project/category/type. */
export function PmsDashboardVolumeReport({
  filters,
  period,
  picked,
  reloadKey,
  onOpen,
  onLoaded,
  onPick,
}: PmsDashboardReportViewProps) {
  const [group, setGroup] = useState<PmsDashboardReportGroup>(() =>
    storedChoice(GROUP_KEY, PMS_DASHBOARD_REPORT_GROUPS, "project"),
  );
  const [sort, setSort] = useState<ReportColumn>(() =>
    storedChoice(SORT_KEY, REPORT_COLUMNS, "completed"),
  );
  const [chart, setChart] = useState<ChartMode>(() => storedChoice(CHART_KEY, CHART_MODES, "flow"));
  const [page, setPage] = useState(1);
  const [data, setData] = useState<PmsDashboardReport | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [drill, setDrill] = useState<DrillQuery | null>(null);
  const latestRequest = useRef(0);

  useEffect(() => {
    const request = ++latestRequest.current;
    setLoading(true);
    setError(null);
    pms
      .dashboardReport({ filters, period, picked })
      .then((next) => {
        if (request === latestRequest.current) {
          setData(next);
          setPage(1);
          onLoaded(next.scope, next.frame);
        }
      })
      .catch((err: unknown) => request === latestRequest.current && setError(pmsErrorText(err)))
      .finally(() => request === latestRequest.current && setLoading(false));
  }, [filters, period, picked, reloadKey, onLoaded]);

  const shown = data?.frame.period === period ? data : null;
  const rowLabel = (row: PmsDashboardReportRow): string =>
    group === "project"
      ? pmsProjectLabel(row.key)
      : group === "type"
        ? typeLabel(PMS_TICKET_TYPES.find((type) => type === row.key) ?? "other")
        : row.label || translate("dashboard.noCategory", "No category");

  const value = (row: PmsDashboardReportRow): number =>
    sort === "rate"
      ? row.created
        ? row.done / row.created
        : 0
      : sort === "change"
        ? row.completed - row.previousCompleted
        : row[sort];
  const unset = (row: PmsDashboardReportRow): number =>
    row.key === "" || row.key === PMS_NO_PROJECT ? 1 : 0;
  // Report.js renderTable: rows with any count, unset project/category last whatever the sort.
  const rows = (shown?.groups[group] ?? [])
    .filter((row) => row.created || row.completed || row.previousCompleted)
    .sort(
      (a, b) =>
        unset(a) - unset(b) ||
        value(b) - value(a) ||
        b.completed - a.completed ||
        rowLabel(a).localeCompare(rowLabel(b)),
    );
  const flowMax = Math.max(1, ...rows.flatMap((row) => [row.created, row.completed]));

  if (!shown) {
    return (
      <>
        {error ? <p className="px-4 py-3 text-xs break-words text-destructive">{error}</p> : null}
        {loading ? (
          <div className="flex justify-center py-6">
            <Loader2 className="size-4 animate-spin text-muted-foreground" />
          </div>
        ) : null}
      </>
    );
  }

  const { frame } = shown;
  const pickedLabel = bucketLabel(frame.picked);
  const open = (
    source: DrillQuery["source"],
    state: DrillQuery["state"],
    title: string,
    row?: PmsDashboardReportRow,
  ): void =>
    setDrill({
      source,
      state,
      bucket: frame.picked,
      until: "",
      group: row ? group : "",
      key: row?.key ?? "",
      title: row ? `${title} · ${rowLabel(row)} · ${pickedLabel}` : `${title} · ${pickedLabel}`,
    });
  const openBug = (bugGroup: PmsBugGroup, head: string, value: string, label: string): void =>
    setDrill({
      source: "created",
      state: "",
      bucket: frame.picked,
      until: "",
      group: bugGroup,
      key: value,
      title: `${head}: ${label} · ${pickedLabel}`,
    });
  // A running period compares with the same span of the previous one, a past one with all of it.
  const previousNote = (count: number): string =>
    frame.cutoff
      ? translate("dashReport.previous", "Same span before: {{count}}", { count })
      : translate("dashboard.previousWhole", "Previous: {{count}}", { count });

  const createdTitle = translate("dashReport.created", "Created");
  const completedTitle = translate("dashReport.completed", "Completed");
  const openTitle = translate("dashReport.open", "New, still open");
  const overdueTitle = translate("dashReport.overdue", "Overdue");
  const doneTitle = translate("dashReport.done", "Done");
  const originTitle = translate("dashboard.bugOrigin", "Origin");
  const causeTitle = translate("dashboard.bugCause", "Cause");
  const series = chart === "priority" ? prioritySeries(shown.priorities) : typeSeries();

  return (
    <div className={cn("flex flex-col gap-4 p-4", loading && "opacity-60")}>
      {error ? <p className="text-xs break-words text-destructive">{error}</p> : null}
      <div className="grid grid-cols-2 gap-2 lg:grid-cols-4">
        <Card
          title={createdTitle}
          value={shown.created}
          note={previousNote(shown.previousCreated)}
          onClick={() => open("created", "", createdTitle)}
        >
          <Change now={shown.created} before={shown.previousCreated} />
        </Card>
        <Card
          title={completedTitle}
          value={shown.completed}
          note={previousNote(shown.previousCompleted)}
          onClick={() => open("completed", "", completedTitle)}
        >
          <Change now={shown.completed} before={shown.previousCompleted} />
        </Card>
        <Card
          title={openTitle}
          value={shown.open}
          tone="text-amber-700 dark:text-amber-300"
          note={translate("dashReport.openShare", "{{percent}}% of new tickets", {
            percent: shown.created ? Math.round((shown.open / shown.created) * 100) : 0,
          })}
          onClick={() => open("created", "open", openTitle)}
        />
        <Card
          title={overdueTitle}
          value={shown.overdue}
          tone="text-destructive"
          note={translate("dashReport.overdueHint", "New tickets still open past their due date")}
          onClick={() => open("created", "overdue", overdueTitle)}
        />
      </div>
      <section className="rounded-lg border border-border/50 p-3">
        <div className="mb-2 flex flex-wrap items-center justify-between gap-2 text-xs">
          <ToggleGroup
            type="single"
            value={chart}
            onValueChange={(value) => {
              const next = CHART_MODES.find((entry) => entry === value);
              if (next) {
                localStorage.setItem(CHART_KEY, next);
                setChart(next);
              }
            }}
            aria-label={translate("dashboard.chartMode", "Chart")}
            variant="outline"
            size="sm"
          >
            <ToggleGroupItem value="flow">
              {translate("dashboard.chartFlow", "Created / Completed")}
            </ToggleGroupItem>
            <ToggleGroupItem value="type">
              {translate("dashboard.chartType", "By type")}
            </ToggleGroupItem>
            <ToggleGroupItem value="priority">
              {translate("dashboard.chartPriority", "By priority")}
            </ToggleGroupItem>
          </ToggleGroup>
          <div className="flex flex-wrap items-center gap-3 text-muted-foreground">
            {chart === "flow" ? (
              <>
                <span className="flex items-center gap-1">
                  <span className="size-2 rounded-sm bg-muted-foreground/40" />
                  {createdTitle}
                </span>
                <span className="flex items-center gap-1">
                  <span className="size-2 rounded-sm bg-callout-note" />
                  {completedTitle}
                </span>
              </>
            ) : (
              series.map((part) => <SeriesKey key={part.key} series={part} />)
            )}
          </div>
        </div>
        {chart === "flow" ? (
          <FlowChart trend={shown.trend} picked={frame.picked} onPick={onPick} />
        ) : (
          <StackChart trend={shown.trend} series={series} picked={frame.picked} onPick={onPick} />
        )}
      </section>
      <section className="rounded-lg border border-border/50">
        <div
          className="flex items-center gap-3 border-b border-border/50 px-3 py-2 text-xs"
          title={translate(
            "dashboard.bugHint",
            "Bug tickets created in the period, by the error origin and error cause recorded on the ticket. Not recorded means the field is empty.",
          )}
        >
          <span className="font-medium">{translate("dashboard.bugTitle", "Bug origin")}</span>
          <span className="ml-auto text-muted-foreground">{pickedLabel}</span>
        </div>
        <div className="grid gap-3 p-3 lg:grid-cols-2">
          <BugList
            title={originTitle}
            rows={shown.bugs.error_origin}
            onOpen={(row) => openBug("error_origin", originTitle, row.value, row.label)}
          />
          <BugList
            title={causeTitle}
            rows={shown.bugs.error_cause}
            onOpen={(row) => openBug("error_cause", causeTitle, row.value, row.label)}
          />
        </div>
      </section>
      <section className="rounded-lg border border-border/50">
        <div className="flex items-center gap-3 border-b border-border/50 px-3 py-2 text-xs">
          <span className="font-medium">{translate("dashReport.by", "By")}</span>
          {PMS_DASHBOARD_REPORT_GROUPS.map((entry) => (
            <button
              key={entry}
              type="button"
              aria-pressed={entry === group}
              onClick={() => {
                localStorage.setItem(GROUP_KEY, entry);
                setGroup(entry);
                setPage(1);
              }}
              className={cn(
                "transition",
                entry === group
                  ? "font-medium text-foreground underline underline-offset-4"
                  : "text-muted-foreground hover:text-foreground",
              )}
            >
              {groupLabel(entry)}
            </button>
          ))}
          <span className="ml-auto text-muted-foreground">{pickedLabel}</span>
        </div>
        {shown.standing ? <StandingNote standing={shown.standing} /> : null}
        <ReportTable
          group={group}
          rows={rows.slice((page - 1) * TABLE_PAGE_SIZE, page * TABLE_PAGE_SIZE)}
          rowLabel={rowLabel}
          open={open}
          sort={sort}
          onSort={(column) => {
            localStorage.setItem(SORT_KEY, column);
            setSort(column);
            setPage(1);
          }}
          flowMax={flowMax}
          titles={{
            created: createdTitle,
            completed: completedTitle,
            open: openTitle,
            overdue: overdueTitle,
            done: doneTitle,
          }}
        />
        {rows.length > TABLE_PAGE_SIZE ? (
          <div className="flex justify-end border-t border-border/50 px-3 py-2">
            <Pager
              page={page}
              pageCount={Math.ceil(rows.length / TABLE_PAGE_SIZE)}
              onPage={setPage}
            />
          </div>
        ) : null}
      </section>
      <DrillDialog query={drill} filters={filters} onClose={() => setDrill(null)} onOpen={onOpen} />
    </div>
  );
}
